# Phase 8 independent audit (8.9, X-01 and X-02)

> **Repository copy.** Committed verbatim from the auditor's output. The
> auditor's scratch paths (`…/scratchpad/…`) are not durable. The
> evidence summaries, the mutation scripts and the probe test are copied
> to `docs/phases/evidence/phase-8-9/audit/`. Full logs were not
> committed.

* **Auditor:** independent context (a fresh agent session that wrote none
  of the Phase 8 code or documents). Same model family as the implementer;
  not a human reviewer.
* **Date:** 2026-12-17.
* **Audited state:** `f8a1a480089362c8b250b4e3ac8e7aedf3233bf2` (detached
  worktree, clean before and after the audit). Phase 8 change set:
  `git diff c5320eb^..f8a1a48` (105 files, +34 031 / −24).
* **Scope (owner):** Phase 8 deliverables and their integration boundaries
  and dependencies. Requirement sources: `phase-8-plan.md`,
  `phase-8-traceability.md`, the 8.x reports and reviews, the ledger, the
  handoff and the user-facing docs.
* **Build isolation:** every cargo command used
  `CARGO_TARGET_DIR=<worktree>/target-audit`, `CARGO_INCREMENTAL=0`.
  Every mutation build log shows `Compiling ce-voice v0.1.0
  (<audit worktree>/…)`.

## 1. Method and sources

1. Read the whole plan (§1–§21), the traceability matrix, the handoff, the
   ledger, the checkpoint, the completion status, the 8.4/8.7/8.8 reports,
   the 8.7 and 8.8 reviews, `voice.md`, `privacy.md`, `README.md`,
   `ARCHITECTURE.md` (Phase 8 parts).
2. Read the production lifecycle code in full: `lifecycle/{mod,policy,
   profiles,erasure,store}.rs`, the key parts of `enroll.rs`,
   `similarity.rs`, and the `ce-core` grant/policy/status types.
3. Checked integration boundaries with `git diff --stat`, `grep`,
   `cargo tree` and the lockfile diff (`boundaries.txt`).
4. Re-ran every gate myself (§4) and compared with the claimed numbers.
5. Wrote two temporary behaviour probes (`zz_audit_probe.rs`, copied in,
   run once, deleted) and nine mutation probes on lifecycle authorization
   and integrity (`mutate89.py`, `run_mut89.sh`; each reverted).
6. Spot-checked the handoff evidence index: every cited file, test name,
   section and count; CI run ids via the GitHub REST API (read-only).

Evidence files in this directory: `verify-full.log`, `verify-summary.txt`,
`verify-exit.txt`, `msrv-full.log`, `msrv-summary.txt`,
`release-voice-{1,2,3}.log`, `release-voice-repeat.txt`, `boundaries.txt`,
`lockfile-diff.txt`, `ci-runs.txt`, `probe-behaviour.txt`,
`zz_audit_probe.rs`, `mutations.txt`, `mut-A*.log`, `mutate89.py`,
`run_mut89.sh`.

## 2. Requirement and sub-phase audit

### 2.1 Sub-phases

| Item | Claim | Verdict | Evidence |
|---|---|---|---|
| 8.0 plan `c5320eb` | plan, decisions D1–D7 | verified | file present; §18 "as executed" note added later in 8.8 (documented) |
| 8.1 contracts `34ab35c` | `ce-core::voice` contracts, no logic | verified | all 15 `ce-core/src/voice/*.rs` files; only `ids.rs` (+8 ids) and `lib.rs` (`pub mod voice`) changed outside it; `event.rs`, `privacy.rs`, `session.rs` unchanged; 36 contract tests pass |
| 8.2 DSP analysis `7399ab4` | `ce.voice.dsp`, `ce.voice.stats`, `ce.voice.cosine`, pipeline, scripted, synth | verified | files introduced in `7399ab4`; `analysis` 20/20 |
| 8.3 integrity, characterization `407219b` | extraction fingerprint, characterization compare/update | verified | `integrity` 12/12, `voice_integrity_contracts` 4/4 |
| 8.4 policy, grants, enrollment, profiles, erasure `5b7d89c` | default deny, grants, erasure, audit | verified in code; **partial against plan §11** | code read in full; lifecycle suites pass; consent withdrawal does not erase (finding A-1, probe P1) |
| 8.5 compatibility `b21a58c` | descriptor, metadata-first decision | verified | `compatibility` 13/13; `Comparator::decide` before values (`similarity.rs`, `profiles.rs:527-541`) |
| 8.6 comparison semantics `6647091` | uncalibrated measure, contract | verified | `comparison_contract` 6/6; `calibrated: false` enforced by `outcome.validate()` |
| 8.7 lifecycle comparison `9cb78e5`+`bb41109`+`58c27c5`+`e4d3a5b`+`c273872` | dual scope, same subject, F-1, F-2 | verified | `profiles.rs:474-545`; mutations A1, A2, A5, A6 killed (§5); `lifecycle_compare` 17/17 |
| 8.8 hardening, evaluation, docs `08296d0`+`4062ac8` | eval module, pinned gate, serde, docs | verified | `evaluation` 10/10, snapshot byte-equal, `serde_roundtrip` 4/4; `4062ac8` also changed `src/eval.rs` (pub field rename), not "tests and documentation only" (A-5) |
| 8.9 audit/handoff | handoff draft | partial | handoff mostly accurate; gaps A-1 (risk register), A-3…A-6 |

### 2.2 Traceability rows

| Rows | Claimed | Verdict | Evidence |
|---|---|---|---|
| A-01 F-1 | done | verified | `Verified` newtype, `refresh` verifies before the only suspension write-back (`profiles.rs:308-338`); `f1_*` (4 tests); mutation A5 killed by 2 of them |
| A-02 F-2 | done | verified with the recorded limitation | `f2_*` gate-held schedules (`tests/common/mod.rs:231` `Gate`); R-1 (M4 survives) remains as recorded |
| A-03 F-3 | done | verified | no document claims a runtime or job service exists |
| A-04, A-05 | done | verified | `phase-8-7-review.md` §1–§8; my re-run reproduces the gates on the later state |
| E-01…E-14, E-16…E-19 | done | verified | `eval.rs`, `tests/evaluation.rs` 10/10 in debug and release ×4, snapshot equality; evaluation labelled synthetic in every section I read |
| E-15 | n/a | verified | no creator exists; `create` not in `SERVED_SCOPES` |
| T-01, T-02 | done | verified (T-02 sampled) | `serde_roundtrip.rs` plus `ce-core` contract suites; 13 sampled types all round-tripped somewhere; not exhaustively proven (§10) |
| T-03 | D5 | verified | no facade/runtime/event integration exists |
| T-04…T-09 | done (lifecycle part) / D5 | verified | suites exist and pass; job parts absent (D5) |
| T-10, T-11, T-12 | done | verified | §4 (my runs) |
| H-01 | done | partial | `voice.md` §4 maps every §12 threat, but the §11/§12 "revocation of session consent erases" mitigation is neither implemented nor listed as residual (A-1) |
| H-02 | done | verified | `phase-8-8-report.md` §6 |
| H-03, H-06, DOC-01, DOC-02 | done | partial | docs exist; Low inaccuracies A-3, A-4, A-6, A-7 |
| H-04 | done | verified | §8 |
| H-05 | limitation | verified | `revoke_grant` doc `mod.rs:538-545`; code holds the lock throughout `mod.rs:546-580` |
| X-01, X-02 | open | this document | — |
| X-03…X-05 | open | partial | §6 |
| X-06 | open | partial | §7 |
| D5-01 | done: no slot | verified | repository search; no slot |
| D5-02 | open | proposal present in handoff §7, labelled unapproved | §6 |
| D5-03 | in force | verified | §3 |

### 2.3 Deep-sampled risk areas (code read)

| Area | Result |
|---|---|
| Policy (`policy.rs:100-145`) | default deny; order as documented; unserved scopes `Restricted`; read failures fail closed; use limits only at admission |
| Grant enforcement (`mod.rs:406-466`) | every grant-scoped operation authorizes under the commit lock; denials audited; a failed use-count write fails closed |
| Comparison authorization (`profiles.rs:474-545`) | `compare` then `extract_representation` on the same grant, one use; grant subject = context subject (`policy.rs:114`) and record subject = context subject (`profiles.rs:252`); probe kind/compatibility decided on metadata before values; stored values verified before scoring |
| Integrity / F-1 (`profiles.rs:95-340`) | metadata-only load for comparison, full verification before any write-back; mismatch blocks and audits code only |
| Concurrency | single `Mutex<State>`; enrollment and update analysis outside the lock with re-authorization, re-load and CAS at commit (`profiles.rs:780-920`, `enroll.rs:500-585`); poisoned lock fails closed |
| Erasure (`erasure.rs`) | block → cancel pending → delete with bounded retries → read-back verification; `verified` only on clean read-back; tombstones bounded; ownership checked for profile erasure (mutation A9 killed) |
| Bounds | grants, profiles, per-subject profiles, enrollments, samples, finished enrollments, pending updates, audit, tombstones, list page, dims all bounded and validated; job/queue fields not enforced (documented, D5) |
| Persistence | `ProfileKind::Persistent` refused (`ce-core/src/voice/profile.rs:48`); in-memory stores only |

Two behaviour gaps were found and confirmed by probes (`probe-behaviour.txt`):
* **P1:** after the session's `voice_profile` consent is withdrawn
  (`ConsentState::Revoked`), every grant-scoped operation is denied
  (`voice.not_authorized`), but the profile stays in memory; `sweep`
  neither erases nor suspends it (profiles held: 1). Plan §11 says profiles
  under withdrawn session consent are erased (A-1).
* **P2:** with a use-limited grant that anchors the profile
  (`max_uses: 3`), the third (last permitted) use is admitted and counted,
  the admission exhausts the anchor, `refresh` then suspends the profile
  and the operation is denied `ProfileNotActive` (A-2).

## 3. Integration boundaries and dependencies

| Check | Result | Evidence |
|---|---|---|
| Facade `communication-engine` depends on `ce-voice` | **no** | no `Cargo.toml` other than the workspace root and `ce-voice`'s own mentions `ce-voice`; `cargo tree -p communication-engine --all-features -e all` contains 0 `ce-voice` lines; `cargo tree -i ce-voice --workspace` shows no dependent |
| Runtime / orchestration wired to voice | **no** | no `.rs` file outside `ce-voice` uses `ce_voice` (one doc comment in `ce-core/src/voice/representation.rs:21`); `ce-core/src/event.rs` unchanged, no `EventPayload` voice variant |
| Phase 7 and earlier crates unchanged since `c5320eb^` | **yes** | `git diff --stat c5320eb^ f8a1a48 -- crates/{ce-orchestrate,communication-engine,ce-audio,ce-audio-intel,ce-speech,ce-semantic,ce-translate,ce-testkit} adapters deny.toml rust-toolchain.toml` → only root `Cargo.toml` (+member, +workspace dep) |
| `ce-core` changes | additive only | `ids.rs` (+8 id types), `lib.rs` (`pub mod voice`), new `voice/` and 4 test files |
| `ce-voice` dependencies | `ce-core`, `ce-audio-intel`; dev: `serde_json`, `uuid` (existing workspace deps) | `crates/ce-voice/Cargo.toml`; `cargo tree -p ce-voice -e normal` |
| Third-party crates added | **none** | `Cargo.lock` diff: `+ce-voice` (workspace) in `7399ab4`; patch bumps `serde`/`serde_core`/`serde_derive` 1.0.229→1.0.230, `serde_json` 1.0.154→1.0.157, `pin-project-lite` 0.2.18→0.2.19 in `e4d3a5b` (owner-approved); no other lockfile change in the range |
| `cargo deny check` | advisories, bans, licenses, sources ok | `verify-full.log` |
| `verify.sh` change | adds the voice step and `ce-voice` to the cross-target checks; nothing removed | `git diff c5320eb^ f8a1a48 -- scripts/verify.sh` |

## 4. Verification matrix (all run by the auditor at `f8a1a48`)

| Command | Exit | Counts | Kind | Duration |
|---|---|---|---|---|
| `bash scripts/verify.sh` (whole script) | 0, "all gates passed" | see rows below | mixed | 790 s |
| ↳ `cargo fmt --all -- --check` | 0 | — | executed | in script |
| ↳ `cargo clippy --workspace --all-targets --all-features -- -D warnings` | 0 | — | executed | in script |
| ↳ `cargo test --workspace --all-targets` | 0 | **576 passed, 0 failed, 7 ignored** | executed (7 ignored: Phase 7 audit reproductions `r1`…`r7`) | in script |
| ↳ `cargo test --workspace --all-features` | 0 | **583 passed, 0 failed, 7 ignored** | executed (incl. doctests) | in script |
| ↳ `cargo doc` (`-D warnings`) | 0 | — | executed | in script |
| ↳ 4 smoke examples | 0 | — | executed | in script |
| ↳ Phase 3–7 release gates | 0 | **51** (11 + 2 + 1 + 2 + 35) | executed | in script |
| ↳ `cargo test --release -p ce-voice` | 0 | **125 passed, 0 failed, 0 ignored** | executed | in script |
| ↳ voice examples `voice_bench`, `lifecycle_bench`, `evaluate_voice` | 0 | output discarded by the script | executed | in script |
| ↳ cross targets `aarch64-apple-ios`, `aarch64-linux-android`, `x86_64-pc-windows-msvc`, `aarch64-apple-darwin`, `wasm32-unknown-unknown` | 0 | 5 `cargo check`s, none skipped | **compile-only** | in script |
| ↳ `cargo deny check` | 0 | advisories ok, bans ok, licenses ok, sources ok | executed | in script |
| `cargo +1.85.0 test --workspace --all-targets` (cargo 1.85.0) | 0 | **576 passed, 0 failed, 7 ignored** | executed | 252 s |
| `cargo test --release -p ce-voice`, run 1 | 0 | 125 / 0 / 0 | executed | 15 s |
| run 2 | 0 | 125 / 0 / 0 | executed | 14 s |
| run 3 | 0 | 125 / 0 / 0 | executed | 15 s |
| `cargo test -p ce-voice --test zz_audit_probe` (temporary) | 0 | 2 / 0 / 0 | executed; file removed afterwards | < 30 s |
| Mutation probes A1…A9 (`cargo test -p ce-voice --tests --no-fail-fast` each) | see §5 | see §5 | executed | ≈ 90 s each |
| CI runs 49854587748, 49854583917 (GitHub REST, read-only) | — | `gates` success, `msrv` success, both at `c273872` | consulted, not used as acceptance | — |

All claimed numbers reproduce exactly (576/0/7, 583/0/7, voice 125,
Phase 3–7 gates 51, MSRV 576/0/7, `cargo deny` ok).

**Not run:**
* workspace MSRV with `--all-features` (not part of the claim);
* the Talktual app and bridge gates, excluded adapters `ce-asr-sherpa` and
  `talktual-bridge` (no change to them in the range);
* CI on `f8a1a48` (the commits after `c273872` are local; not pushed);
* any execution on the cross targets (compile-only);
* any real-speech or biometric evaluation (none is claimed);
* the snapshot on a non-x86_64 host.

## 5. Mutation probes

Each mutation was applied with `mutate89.py` to a clean tree, the whole
`ce-voice` test set was built and run in debug, and the tree was reverted
with `git checkout -- .` (clean confirmed after the batch; see
`mutations.txt`).

| ID | Mutation | Result | Killing tests |
|---|---|---|---|
| A1 | `compare_with_profile` no longer authorizes `extract_representation` (dual scope dropped) | **killed** | `both_scopes_are_required_and_each_call_uses_the_grant_once`, `comparison_audit_records_carry_only_the_profile_id` |
| A2 | profile load skips the record-subject check (`profiles.rs:252`) | **killed** | `another_subject_cannot_compare_and_cannot_tell_the_profile_exists`, `access_is_by_explicit_id_for_the_same_subject_only`, `audit_records_are_operational_and_carry_no_voice_or_personal_data` |
| A3 | policy skips the session-consent check (`policy.rs:132`) | **killed** | `consent_withdrawal_and_policy_outage_fail_closed_everywhere`, `authorization_is_rechecked_at_the_commit_boundary`, `the_policy_denies_by_default_and_names_every_reason`, `both_scopes_are_required_…`, evaluation snapshot and E-14 scenarios |
| A4 | policy skips the grant-subject check (`policy.rs:114`) | **killed** | `the_policy_denies_by_default_and_names_every_reason`, evaluation snapshot and E-14 scenarios |
| A5 | `refresh` writes back without full verification (F-1 regression) | **killed** | `f1_corrupted_values_are_never_written_back_by_a_comparison_suspension`, `f1_sweep_never_writes_an_unverified_record` |
| A6 | comparison skips stored-value integrity before scoring (`profiles.rs:537`) | **killed** | `incompatible_probes_never_reach_corrupted_stored_values` |
| A7 | grant revocation no longer erases anchored profiles (`erasure.rs:52`) | **killed** | 7 tests incl. `the_anchor_grant_governs_suspension_and_revocation`, `revocation_during_an_update_aborts_it_and_erases_the_anchored_profile`, `f2_revocation_racing_a_comparison_is_linearized_at_the_commit_lock` |
| A8 | grant uses are never counted (`mod.rs:445`) | **killed** | `use_limits_count_admissions_not_continuations`, `both_scopes_are_required_…`, `consent_withdrawal_and_policy_outage_fail_closed_everywhere` |
| A9 | profile erasure skips the ownership check (`erasure.rs:389`) | **killed** | `access_is_by_explicit_id_for_the_same_subject_only` |

9 of 9 killed. Every build recompiled `ce-voice` from the audit worktree.
Tree clean after the batch (`mutations.txt`). No probe targets consent
**withdrawal erasure** (A-1): there is no such behaviour to mutate, and no
test asserts its absence or presence.

## 6. Handoff audit (X-03, X-04, X-05)

| Section | Verdict | Notes |
|---|---|---|
| Code state and branch | verified | `4062ac8` + two handoff-only commits (`git diff --stat 4062ac8 f8a1a48` = handoff only); `c273872` = `origin/main`; "tests and documentation only" is inaccurate (A-5) |
| §1 delivered / not delivered | verified with attribution errors | phase attributions for `ce.voice.stats` (8.3, 8.5) and `ce.voice.cosine` (8.6): both were introduced in 8.2 (`7399ab4`) (A-5) |
| §2 architecture and module map | verified (content) | dependency claim true (§3); modules exist; same attribution issue |
| §3 operations list | verified | matches the public methods of `VoiceLifecycle` (plus `new`, `settings`, `limits`) |
| §3 lifecycle states | verified | `EnrollmentState` (9 variants) and `ProfileStatus` (5) match `ce-core` |
| §3 grants, scopes, consent | partial | served scopes and dual-scope comparison correct; "every operation needs two consents" is false for host-level calls (`revoke_grant`, `erase_subject_data`, `end_session`, `sweep`, `status`, `audit_records`, `grant_status`) and for `issue_grant` (consent only) (A-4) |
| §3 integrity, bounds | verified | FNV not tamper-proof stated; bounds as described |
| §4 commands | verified | every command run (§4); compile-only marked |
| §5 evidence index | verified (spot-checked all rows) | files, tests and counts exist: `f1_*` = 4, `lifecycle_erasure.rs` = 11 tests, named tests exist, `Gate` at `tests/common/mod.rs:231`, cited review/report sections exist, evidence files exist, CI ids are real and green at `c273872` |
| §6 risk register | **incomplete** | columns complete (issue, impact, mitigation, residual, owner decision, status); missing A-1 (consent withdrawal does not erase; plan §11) and A-2; VR-07 cites a non-existent verdict `Good` (the enum is `Usable/Marginal/Unusable`) (A-5) |
| §7 D5 placement | verified | stated as approved in principle, deferred, no slot; candidate "Phase 8R" labelled "proposal only; not approved; not implemented"; consistent with plan §4/§19/§21 (no Phase 7 `StageKind`, Phase 7 gates unchanged); nothing implemented (§3) |
| §8 next-phase prerequisites | verified | owner push approval, D5 decision, owner items, integrator rules |

## 7. Ledger and traceability audit (X-06)

| Item | Verdict |
|---|---|
| Ledger decisions D1–D7 | consistent with plan §21 |
| Stage SHAs 8.0–8.7 | correct (each commit exists, subject matches) |
| 8.7 status "accepted with limitations at `c273872`" | consistent with `phase-8-7-review.md` §8 |
| 8.8 row | commits list `08296d0`, `7f8f627` only; the review `398283e` and the follow-up `4062ac8` (which changed code under `src/eval.rs`) are not listed (A-6) |
| 8.9 row "not started" | stale: the handoff was drafted and committed in `918a947`, `cf02bf6`, `f8a1a48`; the checkpoint says "in progress" (A-6) |
| Ledger numbers (562/569 at `c273872`; 576/583, 125 at 8.8) | consistent with my run at `f8a1a48` |
| `phase-8-checkpoint.md` | "Last update: … G2 (8.8) is implemented and being verified" contradicts its own gate table (G2 done) (A-6) |
| `phase-8-completion-status.md` | header still says "8.7 not accepted; 8.8 and 8.9 not started"; it is a point-in-time record but is not marked superseded (A-6) |
| Traceability statuses | supported by evidence except H-01 (partial, A-1); X-rows correctly "open" |
| Over-claims | none material found besides A-1's omission; the evaluation makes no biometric, identity or real-speech claim |

## 8. Owner-constraint check

| Constraint | Preserved | Evidence |
|---|---|---|
| Same-subject comparison needs both `compare` and `extract_representation` | yes | `profiles.rs:482-497`; mutations A1 (drop extract), A2 (drop subject check), A4 (drop grant-subject check) killed |
| Comparison budgets, rate limits, rounding absent | yes | no such code; score returned as computed by `CosineComparator` |
| D7: no cryptographic integrity; FNV never claimed tamper-proof | yes | `integrity.cryptographic` must be false (`profile.rs:223`); docs say "not tamper-proof"; no doc claims tamper detection (one test name says "tampering_is_caught", Info) |
| No persistence; no profile-to-profile or cross-subject comparison | yes | `Persistent` refused; in-memory stores; `compare_with_profile` takes one profile id and one caller probe; cross-subject → `profile_unavailable` |
| No unapproved dependency | yes | §3 |
| No unapproved API/security/runtime/persistence/consent/data-flow change | **partly**: no such change outside `ce-voice`/`ce-core::voice`; but the implemented consent-withdrawal behaviour differs from the approved plan §11 without a recorded owner decision (A-1) | §2.3 P1 |
| D5 not implemented; handoff only proposes | yes | §3, §6 |
| Evaluation synthetic only; no biometric/identity/real-speech claims | yes | `phase-8-evaluation.md` header and limitations; `eval.rs` uses `synth` only |
| Phase 7 orchestration unchanged | yes | §3 |

## 9. Findings

Material = Critical, High or Medium.

| ID | Severity | Location | Issue | Impact | Recommendation |
|---|---|---|---|---|---|
| A-1 | **Medium** | `crates/ce-voice/src/lifecycle/mod.rs:406-466` (`authorize`), `lifecycle/profiles.rs:948-1023` (`sweep`); plan `phase-8-plan.md:244-246` (§11); `docs/phases/phase-8-handoff.md:150-167` (§6); `docs/architecture/voice.md:158-174` (§4); `docs/architecture/privacy.md:134-146` | Plan §11 (approved design under D4): "Revocation of a grant **or of session consent**: … profiles under it move to Revoked and their biometric data is erased." The lifecycle reacts only to grant revocation. When the session's `voice_profile` consent is withdrawn, every grant-scoped operation is denied (fail closed), but the profile and its representation values stay in memory; `sweep` ignores consent (probe P1: profiles held 1 after withdrawal and sweep). No report, review, threat-model row, risk register or traceability row records this deviation; the 8.4 report's deviation list (§14) does not mention it. | Biometric data outlives consent withdrawal until the host separately calls `end_session`, `erase_subject_data` or `DataErasure`, or retention ends. A host integrating from the plan or `privacy.md` ("revocation that triggers erasure") can reasonably expect CE to erase. No unauthorized access results (denial is immediate), so the impact is retention, not use. | Owner decision, then record it: either (a) accept as a limitation and add it to the handoff risk register, `voice.md` §4/§6, `privacy.md` and the traceability (H-01), stating that hosts must call `end_session`/`erase_subject_data` on consent withdrawal, and make it an acceptance item of the D5 candidate; or (b) implement erase-on-observed-withdrawal (e.g. in `authorize`/`sweep`) with tests, which is a consent/data-flow behaviour change needing approval. |
| A-2 | Low | `lifecycle/mod.rs:445-463` (use counted before load), `lifecycle/profiles.rs:308-338` (`refresh` suspends when the anchor is not `Active`) | When a use-limited grant anchors the profile, the last permitted use is admitted and counted, which exhausts the anchor; `refresh` then suspends the profile and the operation is denied `ProfileNotActive` (probe P2, `max_uses: 3`). A grant with `max_uses = N` that anchors a profile can perform at most N−1 operations that need an `Active` profile, and its last attempt suspends the profile as a side effect. | Fail-closed and recoverable (reactivation with a new grant), but surprising: a used-up grant, a profile state change and a misleading denial reason. Not documented or tested. | Decide the intended semantics (e.g. evaluate anchor status before counting, or treat "exhausted by this admission" as active for the admitted operation); add a test; or document it in `voice.md` and the handoff risk register. |
| A-3 | Low | `docs/architecture/voice.md:110-111` | The operations table lists `profile_representations` as `extract_representation` and `update_profile` as `modify_profile`. The code requires `read_profile` + `extract_representation` (`profiles.rs:408-423`) and `enroll` + `modify_profile` (`profiles.rs:711-726`), as the 8.4 report §14 says. | Integrators granting only the documented scope get `ScopeNotGranted`. Under-states required scopes (not a security weakening). | List both scopes per operation, as in `lifecycle/mod.rs:41-49`. |
| A-4 | Low | `docs/phases/phase-8-handoff.md:71`; `docs/architecture/voice.md:83` | "Every operation needs two consents" / "both required at every operation". Host-level calls (`revoke_grant`, `erase_subject_data`, `end_session`, `sweep`, `status`, `audit_records`, `grant_status`) need neither; `issue_grant` needs session consent only. | Over-broad contract statement in the handoff. | Say "every grant-scoped (data) operation"; list host-level calls separately, as `lifecycle/mod.rs:31-37` does. |
| A-5 | Low | `docs/phases/phase-8-handoff.md:6-7, 25-26, 47, 53, 160` | (a) "review follow-up (tests and documentation only)": `4062ac8` also changed `src/eval.rs` (renamed the public field `RepresentationEval::tampered` → `malformed`, doc text) and `examples/evaluate_voice.rs`; no behaviour change. (b) `ce.voice.stats` attributed to 8.3/8.5 and `ce.voice.cosine`/`similarity.rs` to 8.6; both were introduced in 8.2 (`7399ab4`) and refined later. (c) VR-07 says poor input is "accepted as `Good`"; no such verdict exists (`QualityVerdict::{Usable, Marginal, Unusable}`). | Handoff precision. | Correct the three statements. |
| A-6 | Low | `docs/phases/phase-8-progress.md:32-33`; `phase-8-checkpoint.md:14-16`; `phase-8-completion-status.md:11-16` | Ledger 8.9 row says "not started" although the handoff is drafted and committed; 8.8 row omits `398283e` and `4062ac8`. Checkpoint "Last update" contradicts its gate table. Completion status still reads "8.7 not accepted; 8.8 and 8.9 not started" with no superseded marker. | Ledger accuracy (X-06). | Update the ledger rows and checkpoint; mark the completion status as a superseded point-in-time record. |
| A-7 | Info | `crates/ce-voice/src/lifecycle/mod.rs:28-29`; `crates/ce-voice/src/lib.rs:1-3`; `tests/lifecycle_compare.rs:394` | Rustdoc says "the Phase 8.7 job service will add bounded parallelism" (8.7 was re-scoped; D5 deferred). The crate header lists only 8.2–8.4. A test is named `stored_metadata_tampering_is_caught_before_any_decision` (it detects unsealed corruption, not tampering; D7). | Stale wording. | Reword. |
| A-8 | Info | `lifecycle/profiles.rs:579` (`list_profiles`) vs module doc `profiles.rs:31-37` | A record failing integrity during listing is skipped silently: not blocked and not audited, whereas the module doc says a failing record "is blocked and reported". It is never returned, so no data leaks. | Observability; doc mismatch. | Block and audit as `load` does, or narrow the module doc. |
| A-9 | Info | `ARCHITECTURE.md:84-136` | The §1 crate diagram does not show `ce-voice` (the Phase 8 paragraph above it does describe it and the exception to "hosts depend on `communication-engine` only"). | Completeness. | Add `ce-voice` to the diagram. |

No Critical or High finding. No false statement found in `README.md`. In
`privacy.md` and `voice.md` the statements are true as far as they go; A-1
is an omission and A-3/A-4 are inaccuracies.

## 10. Residual risks and limitations of this audit

* Single host (x86_64 Linux, 4 CPUs); cross targets compile-only; the
  snapshot was not run elsewhere.
* Mutation coverage is the nine probes listed; not exhaustive. I did not
  repeat the 8.7/8.8 mutation sets (M4 is recorded as surviving, R-1).
* Code reading covered the lifecycle and comparison paths in depth; the DSP
  feature extraction, analyzer heuristics and `eval.rs` were checked through
  their tests and outputs, not line by line.
* Serde coverage was sampled (13 types), not proven for all (about 100) serde
  types in `ce-core::voice`.
* Concurrency evidence is the existing deterministic gate tests plus code
  reading; no model checking.
* Owner approvals cited by the documents (re-scopes, D-decisions, lockfile
  bumps) were taken from the repository, not confirmed with the owner.
* Standing, owner-accepted risks remain: comparison is
  extraction-equivalent (VR-01), usable as a host-side 1:1 verification
  primitive (VR-02), library calls enforce no grant (VR-03), FNV is not
  tamper-proof (VR-04), no job service (VR-05), synthetic evidence only
  (VR-06).

## 11. Disposition for Phase 8 closure

**NOT ACCEPTED.**

**Justification.**
* The engineering of Phase 8 is sound where I checked it. Every gate
  reproduces exactly at `f8a1a48` (`verify.sh` exit 0; 576/0/7 and
  583/0/7; voice 125 ×4; Phase 3–7 gates 51; MSRV 576/0/7; `cargo deny`
  ok; 5 compile-only targets). Nine authorization and integrity mutations
  are all killed. Integration boundaries hold: no facade, runtime, event
  or Phase 7 change, no third-party crate beyond the approved patch bumps,
  and D5 is only proposed.
* But finding **A-1 (Medium)** is unresolved. The approved design
  (plan §11) erases a subject's biometric profiles when session consent is
  withdrawn; the implementation only denies access and retains the data.
  This deviation in consent and data-flow behaviour has no recorded owner
  decision and is absent from the threat model, the risk register, the
  traceability and the handoff, which are the documents Phase 8 closure
  relies on. I do not judge it immaterial: it concerns biometric data
  retention after consent withdrawal, and the owner constraints require
  consent and data-flow behaviour to be approved.

**Path to ACCEPTED WITH LIMITATIONS** (no code change is necessarily
required):
1. Owner decision on A-1: accept it as a limitation (hosts must call
   `end_session` / `erase_subject_data` on withdrawal; add it to the D5
   candidate's acceptance), or approve implementing erase-on-withdrawal.
2. Record that decision in the handoff risk register, `voice.md` §4/§6,
   `privacy.md`, the traceability (H-01) and the ledger.
3. Record or fix A-2, and correct A-3 to A-6 (documentation).
4. A re-check of those changes (a focused diff review is enough if no
   production code changes; a re-run of `verify.sh` and the lifecycle
   tests if it does).

Standing, owner-accepted limitations that would carry into that
disposition: VR-01…VR-07, F88-1, R-1, R-2, R-4…R-6, synthetic-only
evidence, compile-only cross targets.
