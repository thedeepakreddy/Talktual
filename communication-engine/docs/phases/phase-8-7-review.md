# Phase 8.7 independent re-review (Stage D re-review) and Stage E disposition

> **Repository copy.** Committed verbatim from the reviewer's output. The
> reviewer's scratch paths (`…/scratchpad/…`) are not durable. The small
> evidence artifacts are copied to `docs/phases/evidence/phase-8-7/`:
> * the mutation log and scripts;
> * the `cargo deny` log;
> * the MSRV all-features check;
> * summaries of the clean `verify.sh` run 2 and the MSRV test run.
>
> Full logs were not committed.
>
> These artifacts were saved as `.log` files, which `.gitignore` excludes,
> so the 8.7 Stage E commit did not include them. In 8.8 they were renamed
> to `.txt` and committed. The content is unchanged.

Reviewer: independent reviewer context (Claude, separate context from the implementer; see §7).
Date: 2026-12-16. Scope: Phase 8.7 "lifecycle comparison integration" plus the F-1/F-2/F-3 remediation, at exactly `c273872932de01f664e4325f0978562ab0d4fe59`.

## 1. Reviewed state

| Item | Value |
|---|---|
| HEAD | `c273872932de01f664e4325f0978562ab0d4fe59` ("Phase 8 docs: record the applied lockfile update and gate results") |
| Checkout | detached worktree `…/scratchpad/review-87` (not on a branch) |
| `git status` at start and at end | clean (0 entries in `git status --porcelain`) |
| Ancestry | linear: `6647091` (8.6) → `9cb78e5` (8.7) → `bb41109` (F-1/F-2 code+tests) → `58c27c5` (F-3 docs, completion status) → `e4d3a5b` (Cargo.lock) → `c273872` (docs). No merges. |
| Remote refs | `origin/main` and `origin/claude/youthful-cannon-l2se16` both contain `c273872` (`git branch -a --contains`); `ls-remote` shows `claude/youthful-cannon-l2se16` = `c273872`. |
| Toolchains | rustc 1.97.0 (2d8144b78 2026-07-07) / cargo 1.97.0 (c980f4866 2026-06-30) — pinned by `rust-toolchain.toml`; MSRV rustc 1.85.0 (4d91de4e4 2025-02-17) / cargo 1.85.0; cargo-deny 0.22.0 |
| Installed cross targets | aarch64-apple-ios, aarch64-linux-android, x86_64-pc-windows-msvc, aarch64-apple-darwin, wasm32-unknown-unknown (none skipped by verify.sh) |
| Files changed `6647091..c273872` | 16 files, +2143/−55 (Cargo.lock; ce-core `voice/event.rs`, `voice/representation.rs`; ce-voice `lifecycle/{mod,policy,profiles}.rs`, `similarity.rs`, `scripted.rs`, `examples/lifecycle_bench.rs`, `tests/common/mod.rs`, `tests/lifecycle_compare.rs`; docs `voice-comparison.md`, `phase-8-7-report.md`, `phase-8-completion-status.md`, `phase-8-progress.md`; `scripts/verify.sh` label). No unexpected artifacts. |

## 2. Method

**Read (source, not narrative first):** full `crates/ce-voice/src/lifecycle/profiles.rs`, `store.rs`, relevant parts of `mod.rs` (`lock`, `authorize`, `revoke_grant`, `issue_grant`, `status`), `policy.rs` (`evaluate`, `SERVED_SCOPES`), `erasure.rs` (delete loop), `enroll.rs` (profile insert); `ce-core` `voice/representation.rs` (`RepresentationMeta::fingerprint`, `VoiceRepresentation::{validate,fingerprint,summary}`); `similarity.rs` / `scripted.rs` diff; all of `tests/lifecycle_compare.rs` relevant sections and `tests/common/mod.rs` (fault store, `Gate`). Full diff `6647091..c273872` and per-commit `--stat`; `git show e4d3a5b` (lockfile). Then the narrative: `phase-8-7-report.md`, `phase-8-completion-status.md`, `phase-8-progress.md`, `voice-comparison.md` §1–§11, `privacy.md`, `phase-8-plan.md` (8.7/8.8/8.9 lines), and the owner completion plan §3, §4, Appendix B.

**Write-path trace (every `ProfileStore` write):** `grep` for `profiles.(replace|insert|remove)` and `grants.(put|insert|remove)` across `crates/ce-voice/src`:
* `profiles.replace`: `refresh` (profiles.rs:324), `change_status` (:640), `update_profile` (:912) — only three.
* `profiles.insert`: enrollment `finish` (enroll.rs:758).
* `profiles.remove`: erasure (erasure.rs:227), enrollment failure cleanup (enroll.rs:761).
* grant writes: `authorize` use counting (mod.rs:448), `issue_grant` (:499), `revoke_grant` (:547), sweep/erasure removals.

**Ran:** `scripts/verify.sh` (twice; see the incident in §7 — only run 2 counts), MSRV test + all-features check, `cargo deny check`, 11 mutation experiments (2 repeated ×10, 1 under CPU stress), repeat runs of `lifecycle_compare` (debug ×20, release ×10). Exact commands and results in §4. Evidence logs: `/tmp/claude-0/-home-user-Talktual/365c4d1f-11c5-590f-8e6f-f7549c403af3/scratchpad/review87-out/` (`verify-run2.log`, `msrv-test.log`, `msrv-check-allfeat.log`, `deny.log`, `mutations-run2.log`, `mutate.py`, `run_mut.sh`; `*-TAINTED.log` are the superseded first run, kept for transparency).

## 3. F-1, F-2, F-3

### F-1 — unverified write-back: **CLOSED**

**Defect location (pre-remediation).** `compare_with_profile` → `load_checked(.., verify_values=false)` (profiles.rs:499, :256-262) → `refresh` (:264). When the anchor grant is expired/exhausted and the profile is `Active`, `refresh` writes the whole record (`replace`, :324). Before `bb41109` this write used the record whose values had not been checked. Diff confirms that `sweep` (:964) also called `refresh` on raw `get()` records with no integrity check at all (pre-existing since 8.4).

**Fix.** profiles.rs:308-315: inside the suspension branch, `self.verify(rec)` (= `check_metadata` + `check_values`, :154-164) runs before any write; on failure `block_integrity` (:179-198) inserts into `st.blocked`, audits `ProfileUpdateRefused { profile, code: "voice.integrity_mismatch" }` and returns `Err` — the `replace` at :324 is unreachable on that path. The record written (`next`) is derived from the `Verified` value. `sweep` (:964-969) treats `INTEGRITY_MISMATCH` as "skip and continue"; other errors still abort.

**Per-path trace (can corrupted/unverified values become durable?):**

| Path | Integrity before write | Verdict |
|---|---|---|
| `compare_with_profile` metadata-only load → `refresh` suspension | full `verify` inside `refresh` (:311) | safe |
| `compare_with_profile` itself | writes nothing; values used only after `check_values` (:537) | safe |
| `load` (full) → `refresh` | `check_record` (:257) then `verify` again | safe |
| `list_profiles` → `refresh` | `check_record` (:579) first | safe |
| `sweep` → `refresh` | `verify` in `refresh`; integrity failure → `continue` | safe (was unsafe pre-remediation, also before 8.7) |
| `refresh` retention/revocation branches | erase (remove) only | safe — removal does not persist values |
| `change_status` (suspend/reactivate) | full `load` (:617); `next` derived from verified record, re-sealed | safe |
| `update_profile` | full `load` at admission and commit; `check_record(&next)` (:909) before `replace` | safe |
| enrollment `finish` | inserts a fresh record built from pipeline output, summaries computed from those values; `profile.validate` | not a write-back of stored values; out of F-1 scope |
| erasure / `delete_profile` / `revoke_grant` | `remove` only | safe |

`seal()` is only called on records that passed full verification (refresh/change_status) or were newly built (update/enroll), so re-sealing cannot launder a value corruption. I found no path where a stored record that failed (or skipped) value verification is passed to `replace`/`insert`.

**Regression evidence.** `tests/lifecycle_compare.rs` — `f1_corrupted_values_are_never_written_back_by_a_comparison_suspension` (:573), `f1_metadata_corruption_with_a_due_suspension_writes_nothing` (:606), `f1_legitimate_suspension_still_happens_and_writes_only_verified_data` (:619), `f1_sweep_never_writes_an_unverified_record` (:653). The fault store (`tests/common/mod.rs:145-179`) corrupts on `get` only and counts successful `replace` calls plus the last written record, so a regression shows as a write of corrupted values into the pristine inner store.

**My mutation results (worktree, rebuild confirmed by "Compiling ce-voice (…/review-87/…)" each time; `git status` clean after each):**

| ID | Mutation | Result |
|---|---|---|
| M1 | delete the `verify` block in `refresh` (restores the defect) | **killed**: `f1_corrupted_…`, `f1_sweep_…` |
| M7 | `refresh` verifies metadata only (`check_metadata` instead of `verify`) | **killed**: same two |
| M15 | swallow the verification failure (`Ok(None)`: no block, no error, no write) | **killed**: same two |
| M14 | suppress legitimate suspension entirely | **killed**: `f1_corrupted_…`, `f1_legitimate_…`, `f1_sweep_…`, `only_active_profiles_can_be_compared` |
| M16 | `sweep` aborts on an integrity failure | **killed**: `f1_sweep_…` |
| M5 | skip `check_values` before `Comparator::compare` | **killed**: `incompatible_probes_never_reach_corrupted_stored_values` |

`f1_metadata_corruption_…` is a guard, not a regression test for F-1: metadata corruption is rejected by `check_metadata` before `refresh` in both the old and new code (noted, not a defect).

### F-2 — race tests not reaching the race boundary: **CLOSED, with limitations (R-1)**

**Linearization boundary:** the single `Mutex<State>` commit lock (`mod.rs:382`). `compare_with_profile` holds the guard from `lock()` (:480) through `Comparator::compare` and the audit (:541-544); `revoke_grant` holds it from the grant `put` through erasure and audit (mod.rs:539-569); `update_profile` holds it in Phase C through `replace` (:781-931) and releases it during analysis (Phase B, :772).

**Mechanism.** Test-only gates (`Gate`, Mutex+Condvar, `tests/common/mod.rs:229-262`) placed inside injected dependencies: `GatedComparator::compare` (inside compare's critical section), `FaultyProfiles::replace` (`replace_gate`, inside update's commit), `FaultyGrants::put` (`grant_put_gate`, inside revocation's critical section), `GatedDsp` (analysis, outside the lock). `wait_entered()` deterministically proves the holding operation is inside its critical section before the competitor is started. No production hook was added (production files unchanged by these tests). Timeouts: `HANG_GUARD` 20 s (hang guard), plus `stays_blocked` = `recv_timeout(300 ms)` expecting `Timeout`. No sleeps or retry loops decide outcomes.

**Schedules reviewed:**
1. Revocation vs comparison, schedule 1 (comparison held in comparator): asserts revocation does not finish while held, comparison returns `Compared`, `ProfileCompared.seq < Erasure.seq`, later comparison unavailable.
2. Schedule 2 (revocation held in grant `put`): comparison does not finish while held; then `PROFILE_UNAVAILABLE`, comparator never called, `profiles_erased == 1`.
3. Update vs comparison, schedule 1 (update held in analysis, outside lock): comparison completes meanwhile and equals the pre-update score exactly.
4. Schedule 2 (update held in `replace` under the lock): comparison waits, then equals the comparison against v3 and differs from v2.

**Mutations:**

| ID | Mutation | Result |
|---|---|---|
| M2 | `drop(st)` before `Comparator::compare`, re-lock for audit | **killed 10/10** (`f2_revocation_…`); also killed 5/5 while 6 busy-loop processes saturated the 4 CPUs |
| M10 | `update_profile` holds the commit lock during analysis | **killed** (`f2_comparison_racing_an_update_…`, via the 20 s guard — detection is by timeout, acceptable) |
| M4 | `revoke_grant` drops and re-acquires the lock between the grant `put` and erasure | **survived 10/10** in `lifecycle_compare`, and survived the whole `ce-voice` test set (all suites green) |
| — | update-race schedule 2 | I could not construct a mutation within the current architecture that it kills (the store is only reachable through the commit lock, so any comparison started while the update holds it necessarily sees v3). Consistent with the implementer's own stated limitation. |

**Bounded-observation risk.** `stays_blocked` proves only that the competitor did not *finish* within 300 ms; it does not prove the competitor reached `lock()`. If the competitor thread is not scheduled within 300 ms the schedule degenerates to sequential execution and the test passes (false pass), never false-fails. For M2 this did not happen in 15/15 runs including under CPU saturation, so practical detection is strong; for schedule 2 of each test the post-release assertions are satisfied by the sequential order as well, so their race-exercising value rests on scheduling. This is an inherent limit of black-box testing a std `Mutex` without production hooks; it is honestly disclosed in the test comment (:670-677) and in `phase-8-completion-status.md` §2. Impact is on test evidence only (see R-1).

Repeat runs (unmutated): `lifecycle_compare` debug 20/20 and release 10/10 green (17 tests each).

### F-3 — premature completion / inaccurate refresh docs: **CLOSED** (minor residual inaccuracies in R-3)

Searched all `*.md` in the repo (`communication-engine/docs/**`, README/ARCHITECTURE, root `docs/**`) for 8.7 completion/acceptance claims and for refresh descriptions:
* `phase-8-progress.md:31`: "implemented (`9cb78e5`); Stage D findings F-1–F-3 remediated, not yet accepted" — accurate. `:573` "Stage D remediation (not yet accepted)" — accurate. 8.8–8.9 "not started".
* `phase-8-7-report.md:3-8` status "Not accepted"; §4 step 3 and §11 describe verify-before-write correctly. `:48` "The full `load` still checks metadata and values before refresh, as in 8.4" is true for `load` and is immediately qualified for `compare_with_profile`.
* `phase-8-completion-status.md` §4: disposition "NOT ACCEPTED" pending this review.
* `voice-comparison.md` §11 step 3 (lines 243-251) and the `compare_with_profile` doc comment (profiles.rs:454-468) match the code.
* No document claims 8.7 done/accepted. The only "unchanged from 8.4" hit is the completion status quoting the old text as "Before".
* Root `docs/phase8*/` are the Talktual app's own phase numbering, unrelated to CE Phase 8.

## 4. Verification table

All cargo commands run from `…/scratchpad/review-87/communication-engine` with `CARGO_TARGET_DIR=/home/user/Talktual/communication-engine/target`, after `cargo clean -p ce-voice` (debug, release and each cross target) — see §7 incident.

| # | Command | Exit | Counts | Notes |
|---|---|---|---|---|
| 1 | `bash scripts/verify.sh` (run 2, log `verify-run2.log`) | **0** ("all gates passed") | — | includes every row 1a–1h |
| 1a | ↳ `cargo fmt --all -- --check`; `cargo clippy --workspace --all-targets --all-features -- -D warnings` | 0 | — | |
| 1b | ↳ `cargo test --workspace --all-targets` | 0 | **562 passed, 0 failed, 7 ignored** (69 result lines) | executed; `lifecycle_compare` 17 passed |
| 1c | ↳ `cargo test --workspace --all-features` (incl. doctests, cpal on ALSA null) | 0 | **569 passed, 0 failed, 7 ignored** | executed |
| 1d | ↳ `RUSTDOCFLAGS="-D warnings" cargo doc …`; 4 smoke examples | 0 | — | executed |
| 1e | ↳ Phase 3–7 release gates (audio-intel 11, speech 2, semantic 1, translate 2, orchestration 35 tests + evaluation examples) | 0 | 51 passed, 0 failed | executed |
| 1f | ↳ `cargo test --release -p ce-voice`; `voice_bench`; `lifecycle_bench` | 0 | **111 passed, 0 failed, 0 ignored** | executed; benchmarks ran (output discarded by the script) |
| 1g | ↳ `cargo check … --all-features --target` ×4 + wasm32 `cargo check` | 0 | 5 targets, 0 skipped | **compile only**, no tests executed on these targets |
| 1h | ↳ `cargo deny check` | 0 | advisories ok, bans ok, licenses ok, sources ok | `multiple-versions = "warn"` duplicates (e.g. `jni-sys`) are warnings |
| 2 | `cargo +1.85.0 test --workspace --all-targets` | **0** | **562 passed, 0 failed, 7 ignored** | executed on MSRV |
| 3 | `cargo +1.85.0 check --workspace --all-targets --all-features` | **0** | — | compile only |
| 4 | `cargo deny check` (standalone, cargo-deny 0.22.0) | **0** | as 1h | |
| 5 | `cargo test -q -p ce-voice --test lifecycle_compare` ×20 (debug) / `--release` ×10 | 0 each | 20/20, 10/10 clean, 17 tests each | executed |
| 6 | mutation runs (`run_mut.sh`), §3 | see §3 | 10 of 11 mutations killed | M4 survived |

**Ignored (7, both runs, unchanged):** `r1_hung_workers_accumulate_threads_and_forwarders`, `r2_optional_stage_stopped_directly_is_not_reported_as_degraded`, `r3_attempt_stale_output_race_by_rapid_restart`, `r4_command_latency_under_load`, `r5_restart_with_an_invalid_graph_stops_the_running_pipeline_first`, `r6_engine_metrics_vs_pipeline_counters_beyond_the_findings_limit`, `r7_abandoned_analysis_workers_versus_the_cap` — pre-existing Phase 7 audit reproductions, not 8.x tests.

Counts match the implementer's post-remediation claims (562/569/7; MSRV 562; voice release 111). 8.1–8.6 regression suites (`voice_*_contracts`, `analysis`, `integrity`, `compatibility`, `comparison_contract`, `lifecycle_{policy,enrollment,profiles,erasure,privacy_resources}`) all pass. Not run: Talktual/bridge adapters (`adapters/*` are excluded from the workspace; no adapter code changed), CI itself (I did not query GitHub check-runs; acceptance is not based on CI).

**Lockfile (`e4d3a5b`).** Diff is 10 lines: version + checksum only for `pin-project-lite` 0.2.18→0.2.19, `serde`/`serde_core`/`serde_derive` 1.0.229→1.0.230, `serde_json` 1.0.154→1.0.157. No dependency-list changes, no new crate (114 `[[package]]` entries before and after), no `Cargo.toml` change, `deny.toml` untouched since Phase 1. Patch bumps only.

## 5. Findings

| ID | Severity | Location | Impact | Reproducibility | Required remediation |
|---|---|---|---|---|---|
| R-1 | **Low** (test evidence) | `tests/lifecycle_compare.rs:710-715` (`stays_blocked`), :777-837 schedule 2, :839-916 schedule 2 | (a) Competitor arrival at the commit lock is observed for 300 ms, not forced; under adverse scheduling a schedule degenerates to sequential and can false-pass. (b) Mutation M4 (revocation releases the lock between marking the grant revoked and erasing) survives every ce-voice test, so revocation's single-critical-section property is asserted by code reading only. (c) Update-race schedule 2 has no killing mutation. Production code is correct by inspection (mod.rs:539-569 holds the lock throughout). | M4: `python3 -I review87-out/mutate.py <ce-root> M4`, then `cargo test -p ce-voice --tests` → all green (10/10). | None required for 8.7 acceptance; record as an accepted limitation. Optional (8.8 hardening): an assertion that ties revocation accounting to linearization (e.g. revocation report/audit `profiles_revoked` vs a comparison's refresh erasure) and documentation of the 300 ms observation bound. |
| R-2 | Info | profiles.rs:58-68, 311-326; store.rs:89 | The `Verified` newtype protects only `refresh`'s write; `change_status`/`update_profile` rely on per-path verification, and `ProfileStore::replace` accepts any `ProfileRecord`. `Verified(..)` is constructible anywhere in `profiles.rs`, so "only `verify` can build it" (completion-status §2) is a file-local convention, not a type-system guarantee. No current path is unsafe (§3 trace). | Code reading. | Optional: route every profile write through a helper that takes `Verified`; reword the completion-status claim. |
| R-3 | Low (docs) | `phase-8-7-report.md` §2 ("13 new tests"), §7 ("13 tests", table lists the 2 removed tests, omits the 6 new ones; actual 17), §8 (pre-remediation results incl. "`Cargo.lock` unchanged", deny ok, not labelled as the `9cb78e5` snapshot); `phase-8-completion-status.md` §2 severity labels ("F-1 high", "F-2 medium" vs owner plan Medium / Low); `privacy.md:135` "Phase 8.4 status (local, under review)" and no mention of 8.7 comparison exposure; `phase-8-progress.md:63, :207, :350` forward references to "Phase 8.7" wiring/job service that the re-scope made stale; `phase-8-plan.md` §18 still shows 8.7 = runtime integration (re-scope recorded elsewhere). | Readers may miscount the 8.7 tests or take the §8 table as current; privacy doc lags the implemented comparison capability. None claims 8.7 complete or misdescribes refresh, so F-3 itself is closed. | `grep` as in §3 F-3. | Correct in the next docs pass (8.8 "docs" item is the natural place). |
| R-4 | Info | profiles.rs:964-969, `SweepReport` | Integrity-blocked profiles found by `sweep` are not counted in `SweepReport`; visible only via `status().blocked` and audit. Acknowledged by the implementer. | Code reading. | Optional (8.8 observability). |
| R-5 | Info | representation.rs:247-249, :337-340 | Fingerprints hash `Debug` output (`{self:?}`), which is not a stable serialization format across Rust/struct changes. Harmless while profiles are in-memory only (no persistence, as decided); would matter for any future persistence. FNV is non-cryptographic and documented as such. | Code reading. | None now; must be revisited before any persistence work. |
| R-6 | Info | profiles.rs:191-194 | Integrity failures found by comparison or sweep are audited as `ProfileUpdateRefused` (pre-existing 8.4 pattern), a slightly misleading event name for non-update operations. Contains only id + code (no values). | Code reading. | Optional. |
| R-7 | Info | similarity.rs (`Comparator::decide` required), mod.rs (`LifecycleDeps.comparator`, `in_memory` param), representation.rs (`RepresentationSummary.meta_fingerprint`) | Public API/serde breaking changes for out-of-tree implementers and pre-8.7 JSON. Documented in the 8.7 report §9 as owner-approved Stage B decisions (I verified the documentation, not the owner approval itself). | Code reading. | None. |

No critical, high or medium findings. No unresolved security or data-integrity defect.

Other checks with no finding: `unsafe_code = "forbid"` in `[workspace.lints.rust]`, ce-voice/ce-core inherit it (`[lints] workspace = true`; ce-core also `#![forbid(unsafe_code)]`); no `unsafe` in the changed code. Error paths: integrity errors carry only the code in context (`detail`); `ProfileRecord`'s `Debug` is redacted; poisoned lock fails closed. Audit privacy: `ProfileCompared { profile }` only; the test checks absence of score, values, rate, reason names and subject in all audit records; F-1 tests check no `"values"`/`"score"` in audit JSON.

## 6. Owner-decision preservation check

| Decision | Evidence | Preserved |
|---|---|---|
| Comparison needs **both** `compare` and `extract_representation`, same grant, same subject | profiles.rs:482-497 (two `authorize` calls, one use); policy.rs `evaluate` binds grant subject/session/purpose to the context; `load_checked` :252 binds record subject; M6 (drop the extract requirement) killed | yes |
| No budgets, rate limits or rounding | no such code; score returned as computed; doc §11 "no comparison budget, rate limit or rounding" (test-checked) | yes |
| FNV fingerprints non-cryptographic, corruption detection not tamper-proof (D7) | representation.rs:243-246, :540-546; `voice-comparison.md:269-270`; report §3 | yes |
| No persistence | in-memory stores only (store.rs:8-10); no new I/O | yes |
| No profile-to-profile or cross-subject comparison | API takes one profile id + one caller-held probe; cross-subject → `profile_unavailable`, indistinguishable from unknown (test :204) | yes |
| Crafted-probe vector-reconstruction risk documented candidly | `voice-comparison.md:218-226` ("32 crafted probes reconstruct", "extraction-equivalent"), mod.rs module docs, policy.rs docs; test `the_documented_contract_states_the_exposure_honestly` | yes |
| Host-side 1:1 verification risk documented | `voice-comparison.md:300-302`; profiles.rs:472-473 | yes |
| No new dependencies | Cargo.lock: patch bumps only, 114 packages before/after; no Cargo.toml change | yes |
| D5 runtime/job service not implemented | no runtime/facade/event-payload changes in the diff; deferred per report §1/§10 | yes |

## 7. Limitations of this review

* **Not a human reviewer.** I am a separate context of the same model family as the implementer. I had no access to the original Stage D review artifact (finding text E1 etc. is referenced but not in the repo), so F-1–F-3 were taken from the owner's completion plan §3.
* **Build-sharing incident (disclosed).** My first `verify.sh` run and first mutation batch shared `CARGO_TARGET_DIR` with `/home/user/Talktual` (which has uncommitted ce-voice changes) and, for mutations, with a `git archive` copy at a different path. Cargo hashes workspace crates by workspace-relative path, so those builds could have linked another checkout's ce-voice or skipped recompiling a mutation. I discarded all of those results (kept only as `*-TAINTED.log`), ran `cargo clean -p ce-voice` for debug, release and all five cross targets (and with 1.85.0 before MSRV), deleted the copy, and re-ran `verify.sh`, MSRV, `cargo deny`, all mutations and repeat runs **from the review worktree only**, while the coordinator confirmed the other session was idle. Every mutation build output shows `Compiling ce-voice v0.1.0 (…/scratchpad/review-87/…)`, and run-2 test listings do not include the other checkout's `tests/evaluation.rs`. The tainted and clean runs gave identical results. One residual note: my first run wrote the scratchpad files `mutations.log` and `verify-87.log`; if files with those names already existed there (other sessions use that scratchpad) they were overwritten. Both are now in `review87-out/` as tainted logs. No repository file was affected.
* **Mutation coverage** is the 11 mutations listed; it is not exhaustive. M4 survived (R-1).
* **Concurrency evidence** is test-based on one 4-CPU Linux machine; no loom/model checking; cross targets are compile-only.
* **Not run:** CI (not queried), Talktual/bridge gates, adapters outside the workspace, any real-speech or biometric evaluation (none is claimed).
* **Stage E process:** the repository defines Stages A–C (and references D) but contains no written Stage E procedure. Past sub-phases were closed as "accepted by the user" in `phase-8-progress.md`. My disposition below is the independent reviewer's Stage E recommendation; recording it in the ledger, and owner acceptance under that convention, are outside this review.

## 8. Stage E disposition

**ACCEPTED WITH LIMITATIONS**

**Rationale.** F-1 is fixed by a full verification of the record inside `refresh` before the only write-back that metadata-only loads could reach. Every other profile write path verifies the record or writes a freshly built one. Five targeted mutations of that fix are each killed by the regression tests. F-2's tests now hold one operation inside the commit lock with deterministic gates, use no sleeps or retry loops to decide outcomes, and kill the lock-scope mutations M2 (10/10, also under CPU saturation) and M10. F-3: no document claims 8.7 is complete, and the refresh semantics are described correctly. All gates pass on the exact commit: `verify.sh` exit 0, default-feature tests 562/0/7 ignored, all-feature tests 569/0/7, MSRV 562/0/7, `cargo deny` clean. The lockfile change is patch bumps only. Every owner decision is preserved. No material security or data-integrity defect remains.

**Accepted limitations:**
1. R-1: the race tests observe competitor blocking for a bounded 300 ms, so the race-exercising value of their second schedules depends on scheduling. Revocation's single-critical-section property (mutation M4) is not detected by any test. Update-race schedule 2 has no killing mutation.
2. R-2: the `Verified` type guarantee is local to `refresh`. Other write paths are safe by per-path verification, not by type.
3. R-3: minor documentation inaccuracies (8.7 test counts and §8 snapshot labelling, severity labels, stale `privacy.md` and forward references). To be corrected in the next docs pass.
4. R-4: `sweep` does not report integrity-blocked profiles in `SweepReport`.
5. Standing, by owner decision: comparison is extraction-equivalent (crafted-probe reconstruction). It can serve as a host-side 1:1 verification primitive. There are no budgets, rate limits or rounding. FNV fingerprints detect corruption but are not tamper-proof (D7). Fingerprints hash Debug output, which must be revisited before any persistence (R-5).
6. Evidence is synthetic and deterministic only. Cross targets are compile-only. CI was not consulted.
