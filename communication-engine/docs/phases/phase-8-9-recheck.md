# Phase 8.9 re-check: A-1 implementation and audit corrections

> **Repository copy.** Committed verbatim from the reviewer's output. The
> reviewer's scratch paths (`…/scratchpad/…`) are not durable. The
> evidence summaries, the probes and the mutation scripts are copied to
> `docs/phases/evidence/phase-8-9/recheck/`. Full logs were not
> committed.

* **Reviewer:** independent re-checker (fresh context; did not write any of the change set).
* **Date:** 2026-12-17.
* **Exact SHA:** `b4f0d7aa776e8575515859cdd54f52650af18ebc` (detached worktree `recheck-89`).
* **Scope:** `git diff f8a1a48..b4f0d7a`, which is `fec9429` (audit record, docs only), `3a99614` (A-2…A-9 doc corrections and rustdoc) and `b4f0d7a` (A-1, owner decision B: erase on consent withdrawal). Checked against the audit `phase-8-audit.md` §9/§11, plan §11 and the owner constraints.

## 1. Method

1. **Code reading.** I read the full diff and every `VoiceLifecycle` function that takes `lock()`: `lifecycle/{mod,enroll,profiles,erasure,policy}.rs`. I also read the test harness (`tests/common/mod.rs`) and the new and changed tests.
2. **Behaviour probes.** I wrote 9 probe tests (P1–P9, `zz_recheck_probe.rs.txt`) and ran them in a separate `git archive` copy of `b4f0d7a` with its own target dir, never in the worktree.
3. **Mutation probes.** I ran 13 mutations (R1–R13) against the whole `ce-voice` test suite (release, `--tests --no-fail-fast`, baseline 130/0/0). Then I cross-checked the surviving mutants against my probes. After each mutation the file was restored, and the result was compared with `git show b4f0d7a:` (identical).
4. **Doc check.** I checked the A-2…A-9 corrections and the new docs (VR-08, privacy.md, handoff, ledger, traceability, checkpoint) against the code.
5. **Gates.** I re-ran `scripts/verify.sh`, MSRV and the release lifecycle tests ×3 myself, in the worktree with `CARGO_TARGET_DIR=…/recheck-89/target-recheck`.

## 2. A-1 implementation assessment

### 2.1 Mechanism (as built)

* **`authorize`** (`mod.rs:480-488`) records `ctx.session` into `State.withdrawn` when three things hold:
  * the consent source returns `Ok(ConsentState::Revoked{..})`;
  * the presented grant exists with `grant.session == ctx.session`;
  * the grant has `revoked_at == None`.

  The policy then denies the request (`SessionConsentMissing`).
* **`lock()`** (`mod.rs:398-405`) calls `apply_withdrawals` (`mod.rs:420-449`) first, under the same guard. For each recorded session, it calls `revoke_locked` on every grant of that session that is not revoked (expired grants included). This is the old `revoke_grant` body, now crate-private:
  * the grant is marked revoked;
  * `run_erasure(Grant{g}, GrantRevoked)` blocks the profiles anchored to `g`, terminates the enrollments under `g` as `Revoked`, cancels the pending updates under `g`, removes the profiles, verifies, writes tombstones, and audits the `Revoked` status;
  * a `GrantRevoked` audit event follows.
* **`sweep`** (`profiles.rs:952-971`) polls `voice_profile_consent` for each session that holds a grant that is not revoked. It records the `Revoked` ones and applies them. Their incomplete erasures are counted in `SweepReport.erasures_incomplete`.

### 2.2 Plan §11 conformance (session-consent withdrawal)

| Plan §11 element | Result | Evidence |
|---|---|---|
| Profiles under the session's grants → `Revoked`, biometric data erased | **Met** for profiles whose anchor grant belongs to the session. Erasure cause `GrantRevoked` → terminal `Revoked` (`erasure.rs:39-45`); the record (values included) is removed and verified. | repo tests `a_withdrawal_seen_at_access…`, `sweep_erases_after…`; probe P6 (expired anchor grant: erased) |
| Running jobs' results discarded | **Met**. An `update_profile` mid-analysis returns `voice.cancelled` and writes nothing. An `add_sample` mid-analysis returns `Revoked` and nothing is kept. | P8 (writes = 0, profiles = 0), P9 |
| Enrollments ended | **Met**, with one nuance: an enrollment call that itself observes the withdrawal ends `Failed{NotAuthorized}` (via `end_for_denial`, because the grant is not yet revoked). Enrollments ended by `apply_withdrawals` end `Revoked`. Candidate samples are discarded either way. | P5 (C-6) |
| Queued jobs cancelled | N/A: there is no job service (D5, deferred). The handoff's D5 acceptance now adds a pushed `update_consent`. | handoff §7 |
| Withdrawal observed by an operation | Recorded at once, and access is denied at once. Erasure happens at the **next** critical section (any lifecycle call that takes the lock), not in the observing call itself. | VR-08 says exactly this |
| Withdrawal nobody observed | Erased at the next `sweep`. If nothing ever calls the lifecycle again, the data stays held. Access is still denied. Documented (handoff §8 tells integrators to call `sweep` periodically). | C-4 |
| `Denied` / `Unknown` / source error | Deny, no erasure (authorize and sweep). | `only_an_explicit_withdrawal_erases`; mutants R4/R5 killed |

**Gaps (not fail-open; retention only):**
* **Re-anchored profiles are not erased (P2, C-5).** A profile enrolled in session 1 and later reactivated with a session-2 grant has its anchor moved to that grant (`profiles.rs:637`). Withdrawing session 1's consent leaves it in place, while `end_session(1)` would erase it, because it covers `rec.session`. The same holds for a profile whose anchor grant no longer exists. This matches the owner's wording ("the profiles that session's grants hold") but is not documented.
* **Transient grant-store `get` errors drop the withdrawal (P1, C-2).** See §2.5.

### 2.3 Concurrency and linearization, per `lock()` caller

The general argument is that `apply_withdrawals` runs first in the critical section, before any caller logic. So its effect equals one host `revoke_grant(g)` per live grant of the session, linearized immediately before the operation. Every operation already has to tolerate exactly that interleaving between its critical sections, because `revoke_grant` is a public call that takes the same lock. The F-2 tests and the 8.7/8.8 reviews cover that design. No `lock()` call happens while a guard is held: `revoke_locked`, `run_erasure`, `terminate`, `refresh`, `authorize` and `audit` never call `lock()`. I checked this by grep and by reading the code. So there is no re-entrancy and no deadlock. The pipeline mutex is never taken under the commit lock.

| Caller | What applying an erasure at lock time does | Verdict |
|---|---|---|
| `issue_grant` | Consent is checked before `lock()`, and the insert happens after apply, so a new grant is never collateral damage. | OK (P7: old data erased, new grant `Active`) |
| `grant_status`, `status`, `audit_records`, `enrollment_status` | These read accessors may now perform erasures (a side effect in an observer). They return post-erasure state. | OK by design |
| `revoke_grant(g)` | If the withdrawal was recorded, `lock()` already revoked and erased, so the host's report reads `already_revoked: true, profiles_erased: 0`. The audit is correct. | OK, but the report is misleading (P3, C-7) |
| `begin_enrollment` / `finish_enrollment` / `cancel_enrollment` | Single section. A revoked grant leads to `GrantRevoked` denial and `end_for_denial` → `Revoked`. A withdrawal seen in this section leads to `Failed{NotAuthorized}`. | OK (C-6) |
| `add_sample` (Phase A / analysis / Phase C) | In Phase C, `lock()` applies the withdrawal: `terminate` cancels the token and removes the candidate. `get_mut` then returns `None`, `finished_status` reports `Revoked`, and the analysis result is dropped. | OK (P9) |
| `update_profile` (A / analysis / C) | In Phase C, `lock()` applies the withdrawal and the pending ticket is removed. `pending.remove(&ticket)` then returns `None`, so the update is `voice.cancelled` and nothing is written. No stale write-back, no resurrection (the CAS fails on a missing record anyway). | OK (P8: writes = 0) |
| `profile`, `profile_representations`, `list_profiles`, `suspend`/`reactivate` | Erasure happens first, then `authorize` denies (`GrantRevoked`). | OK |
| `compare_with_profile` | Single section. Erasure happens first, then a denial. No value is read. | OK |
| `erase` / `delete_profile` | Withdrawal erasure, then authorize, which denies on the revoked grant. A caller of another live grant of the subject gets `already_erased` via the tombstone. | OK |
| `erase_subject_data`, `end_session` | Withdrawal erasure (status `Revoked`), then the requested erasure. Its report counts only what remained. | OK (report undercount is informational) |
| `sweep` | `lock()` applies the already recorded withdrawals. Their incomplete count is not reported; only the second, sweep-polled apply is counted. Then the profile refresh and grant clean-up run (revoked grants that anchor nothing are removed). | OK; reporting nuance (C-3) |

No double termination: `terminate` on a missing enrollment returns `Err` and is not counted. No panic paths were added. A panic inside `apply_withdrawals` would poison the mutex and fail closed, as for any other path.

### 2.4 Boundedness and abuse

* **`withdrawn` is bounded.** A session is inserted only for a live grant whose session equals `ctx.session` (in `authorize`) or for a session holding a live grant (in `sweep`). Every `lock()` drains the set, and a session is re-inserted only on a store error. So the set never holds more sessions than the grant store has (≤ `max_grants`). Each apply costs O(sessions × grants) store reads, bounded the same way.
* **Cross-session erasure is not possible.** A caller can only cause the observation of a withdrawal that the host's `ConsentSource` really reports for that session. Mutant R7 records the grant's session instead of `ctx.session`, which is the real cross-session vector, and it is killed by `a_caller_cannot_trigger_another_sessions_erasure`. The same-session guard itself is redundant for safety (R6 survives and is equivalent, because `ctx.session` is what gets inserted), and so is the live-grant guard (R8 survives; it is a boundedness and efficiency guard only).
* **Nothing is erased on source errors, `Denied` or `Unknown`.** R4 and R5 are killed. Fail-closed behaviour is unchanged: the consent check still denies.

### 2.5 Failure semantics

* **Grant write failure.** If `grants.put` fails in `revoke_locked`, the session is re-recorded and retried at the next section. Tested; R10 killed.
* **`grants.ids()` failure.** The session is re-recorded.
* **Per-grant `grants.get` failure** (`mod.rs:432-435`, C-2). The grant is filtered out silently and the session is **not** re-recorded. Later calls do not retry. Only a later `sweep`, or a new observation by a call on that grant, recovers it (P1: 1, 1, 1 profiles, then 0 after sweep). The rustdoc at `mod.rs:413-414` ("A session whose grants could not be read … stays recorded") is therefore inaccurate for this case.
* **Incomplete erasure** (profile store `remove` failing, C-3). The profile stays blocked: unreadable, `status().blocked = 1`. The audit records `Erasure{GrantRevoked, Failed|Incomplete}`.
  * `sweep` neither retries it (blocked records are skipped) nor reports it, when the apply happened at an earlier `lock()` (P4: sweep `erasures_incomplete = 0`).
  * The host must call `revoke_grant(g)` to retry; that worked (P4).
  * This is documented in the rustdoc and VR-08 only as "a repeated request retries". The host gets no report naming the grant except through the audit trail.
* **Audit.** Every withdrawal-driven revocation emits the erasure state trace, `Profile{status: Revoked}`, `Erased{…}` and `GrantRevoked`. Nothing distinguishes a consent withdrawal from a host revocation (Info).

### 2.6 Public API and dependencies

* Only `pub(crate)` items were added: `State.withdrawn`, `apply_withdrawals`, `revoke_locked`. No `pub` line changed in `ce-voice` or `ce-core`. `ce-core`, the facade, the adapters and the scripts have an empty diff.
* `Cargo.toml`, `Cargo.lock`, the crate manifests, `deny.toml` and `rust-toolchain.toml` have an **empty diff** (`api-deps.txt`).
* The observable behaviour change of existing public calls (they can now erase at lock time) is the approved decision B.
* Minor ordering change: `sweep` now calls `grants.ids()?` before retention processing, so a grant-store `ids` failure aborts the sweep before expiry handling (C-13, Info).

### 2.7 The new tests

The 5 tests in `lifecycle_consent_withdrawal.rs` are meaningful. Together they kill R1, R2, R3, R4, R5, R7, R9, R10 and R13.

Coverage gaps:
* **Expired (not revoked) anchor grants are untested** (C-1). Restricting either apply or the sweep poll to `Active` grants (R11, R12) survives the whole suite, although it would retain the data of expired-grant profiles: they would only be suspended. My probe P6 kills both, and the base code behaves correctly.
* **No test drives a withdrawal through the multi-phase paths** (update, add_sample). My P8 and P9 show these are correct.
* The `lifecycle_policy.rs` edit moves the withdrawal check to a second session so that the outage checks keep their data. This is legitimate. The "restore consent → access again" assertion was dropped, correctly, because a withdrawal is now irreversible.

## 3. Mutation probes (reviewer-run; `mutations-recheck.txt`, logs `mut-*.log`)

| ID | Mutation | Result | Killed by |
|---|---|---|---|
| R1 | `lock()` does not apply withdrawals | killed | 2 consent-withdrawal tests |
| R2 | `authorize` does not record | killed | 2 consent-withdrawal tests |
| R3 | `sweep` does not poll consent | killed | `sweep_erases_after…` |
| R4 | `authorize` records any non-granted state (Denied/Unknown) | killed | `only_an_explicit_withdrawal_erases` |
| R5 | `sweep` erases on non-granted state or source error | killed | `only_an_explicit_withdrawal_erases` |
| R6 | drop the same-session guard (still records `ctx.session`) | survived | equivalent for safety (§2.4) |
| R7 | drop the guard and record the **grant's** session (cross-session) | killed | `a_caller_cannot_trigger_another_sessions_erasure` |
| R8 | drop the live-grant guard in `authorize` | survived | equivalent (efficiency only) |
| R9 | apply revokes every session's grants | killed | `a_withdrawal_seen_at_access…`, `consent_withdrawal_and_policy_outage…` |
| R10 | no retry after a failed revocation (W4) | killed | `a_store_failure_defers…` |
| R11 | apply only to `Active` (non-expired) grants | **survived** the suite; killed by reviewer P6 | gap C-1 |
| R12 | sweep polls only `Active` grants' sessions | **survived** the suite; killed by reviewer P6 | gap C-1 |
| R13 | withdrawal marks grants revoked but runs no erasure | killed | 3 consent-withdrawal tests |

The implementer's W1–W4 (`a1-mutations.txt`) match my R1, R2, R3 and R10. All probes and mutations were run outside the worktree, and the sources were verified identical to `b4f0d7a` afterwards.

## 4. A-2…A-9 verification

| ID | Audit recommendation | Status at `b4f0d7a` | Notes |
|---|---|---|---|
| A-2 | decide, test or document | **Recorded** as VR-09 (`voice.md`) and in the handoff register (owner decision listed in handoff §8 item 3) | Consistent with code: `authorize` counts the use, then `refresh` suspends on an `Exhausted` anchor. No behaviour change, as intended. |
| A-3 | list both scopes | **Fixed** (`voice.md` table: read_profile + extract_representation; modify_profile + enroll; `erase` = delete; host calls separated) | Pre-existing nit outside A-3: `cancel_enrollment` and `enrollment_status` are listed under `enroll` but do not call `authorize` (they check subject and grant only). Info. |
| A-4 | "every grant-scoped operation" | **Fixed** in `voice.md` and the handoff | The host-level list omits `grant_status` (harmless). |
| A-5 | (a) eval.rs change, (b) 8.2 attribution, (c) `Good` | **Fixed**: (a) code-state line, (b) tables, (c) "rated `Usable`" matches `QualityVerdict::Usable` | The same code-state line is now **stale** after `b4f0d7a` (C-8). |
| A-6 | ledger, checkpoint, status | **Fixed**: 8.8 row lists `398283e` and `4062ac8`; 8.9 row updated; checkpoint state and gate table consistent; completion-status has a superseded banner | |
| A-7 | reword rustdoc, crate header, test name | **Partly fixed**: the `mod.rs` rustdoc and the `lib.rs` header are fixed; the test `stored_metadata_tampering_is_caught_before_any_decision` (`lifecycle_compare.rs:394`) is **not renamed**, although the ledger says "A-3 to A-7 … corrected" | C-9 (Info) |
| A-8 | block and audit, or narrow the doc | **Recorded** in the handoff register as an optional fix | The module doc `profiles.rs:35-37` still says a failing record "is blocked and reported" (C-10, Info). |
| A-9 | add `ce-voice` to the diagram | **Fixed**, but the box sits on the facade's re-export connector; `ce-orchestrate`'s `▼` now has no stem | C-11 (Info) |

## 5. Docs and ledger accuracy

* **True statements.**
  * `voice.md` VR-08 and the threat-model row, `privacy.md`, the handoff §3 bullet and A-1 register row, and handoff §8 item 4 accurately describe the mechanism: deny at once; erase at the next lifecycle call or `sweep`; `Denied`/`Unknown`/errors do not erase.
  * The ledger's 8.9 section is accurate: no public API change, 5 tests, W1–W4 killed.
  * The checkpoint's verification numbers are accurate: 581/588/7, voice 130, MSRV 581, all reproduced.
* **Omissions.** The docs do not mention the re-anchoring boundary (C-5), the `get`-error drop (C-2) or the unreported incomplete erasure at lock time (C-3).
* **Inaccuracies.**
  * The rustdoc's "grants could not be read … stays recorded" is wrong for per-grant read errors (C-2).
  * The handoff "Code state" line still names `4062ac8` and says "Later commits change documentation and evidence only", which is false since `b4f0d7a` changes production code (C-8).
  * Handoff §5 (evidence index, X-04) has no row for the A-1 fix: `lifecycle_consent_withdrawal.rs`, `verify-a1.txt`, `msrv-a1.txt`, `a1-mutations.txt` at `b4f0d7a` (C-8).
* **Ordering and evidence nits.** The `voice.md` VR table lists VR-08/09 before VR-07. `msrv-a1.txt` has no toolchain-version line, but its totals match my 1.85.0 run (C-12).
* **Traceability.** H-01 and X-01…X-06 are updated. X-06 is correctly left open until the final disposition.

## 6. Verification matrix (reviewer-run at `b4f0d7a`)

| Command | Exit | Counts (passed/failed/ignored) | Kind |
|---|---|---|---|
| `bash scripts/verify.sh` (rustc 1.97.0) | 0 ("all gates passed") | see sub-rows | mixed |
| ↳ fmt --check, clippy `-D warnings` (all targets, all features), rustdoc `-D warnings` | ok | — | executed |
| ↳ `cargo test --workspace --all-targets` | ok | **581/0/7** | executed (7 ignored) |
| ↳ `cargo test --workspace --all-features` | ok | **588/0/7** | executed (7 ignored) |
| ↳ smoke examples (4) | ok | — | executed |
| ↳ Phase 3–7 release gates | ok | 11 + 2 + 1 + 2 + 35 = **51**/0/0 | executed |
| ↳ `cargo test --release -p ce-voice` + 3 voice examples | ok | **130**/0/0 | executed |
| ↳ cross targets (aarch64-apple-ios, aarch64-linux-android, x86_64-pc-windows-msvc, aarch64-apple-darwin, wasm32) | ok (5 × Finished, 0 skipped) | — | **compile-only** |
| ↳ `cargo deny check` | ok | advisories, bans, licenses, sources ok | executed |
| `cargo +1.85.0 test --workspace --all-targets` | 0 | **581/0/7** (73 binaries) | executed (MSRV) |
| `cargo test --release -p ce-voice --test lifecycle_consent_withdrawal --test lifecycle_policy --test lifecycle_erasure --test lifecycle_compare` ×3 | 0, 0, 0 | 17 + 5 + 11 + 8 = **41**/0/0 each run | executed |
| Reviewer probes P1–P9 (outside the repository) | 0 | 9/0/0 | executed |
| Reviewer mutations R1–R13 (`ce-voice --tests`, release; baseline 130/0/0) | — | 9 killed, 4 survived (2 equivalent, 2 test gap) | executed |

All claimed numbers reproduce exactly.

## 7. Findings

| ID | Severity | File:line | Issue | Impact | Recommendation |
|---|---|---|---|---|---|
| C-1 | Low | `tests/lifecycle_consent_withdrawal.rs` (gap); `lifecycle/mod.rs:434`, `profiles.rs:957-962` | No test covers a withdrawal whose anchor grant is **expired** (not revoked). Mutants R11 and R12 (only `Active` grants) survive the full suite. The base code is correct (probe P6). | A regression would silently retain expired-grant profiles after withdrawal; they would only be suspended. | Add a test: short-TTL grant, enroll, expire, withdraw, then sweep and a call; assert erased. |
| C-2 | Low | `lifecycle/mod.rs:432-435` (filter), rustdoc `mod.rs:413-414` | A transient `GrantStore::get` error while applying a withdrawal silently skips that grant, and the session is not re-recorded. Later calls do not retry; only `sweep` or a new observation recovers it (P1). The rustdoc says unreadable grants stay recorded. | Biometric data retained (unreadable; access denied) until the next sweep after a store hiccup. The doc is inaccurate. | Re-record the session when any `get` fails during the filter, or narrow the rustdoc. Add a fault test (`grant_get`). |
| C-3 | Low | `lifecycle/mod.rs:398-405` (`lock()` discards the count); `profiles.rs:974` | An incomplete or failed withdrawal erasure applied at an ordinary `lock()` leaves the profile blocked. Nothing retries it automatically: `sweep` skips blocked records and does not count it. It surfaces only as the audit `Erasure{GrantRevoked, Failed/Incomplete}` and `status().blocked` (P4). | Data may remain blocked indefinitely unless the host monitors the audit trail or status and calls `revoke_grant(g)`. | Document the host duty in VR-08, or have `sweep` retry the erasure of revoked anchors whose profiles are blocked. |
| C-4 | Info | `lifecycle/mod.rs:480-488`; VR-08 | Erasure happens at the next critical section after the observing call, or at `sweep`, not inside the observing call. With no further call and no sweep, the data stays in the (possibly host-supplied) store. | Bounded by host behaviour. Access is denied meanwhile. | Accept as documented (VR-08; handoff §8 asks hosts to sweep periodically). D5's pushed `update_consent` removes it. |
| C-5 | Low | `lifecycle/profiles.rs:637` (re-anchor), `erasure.rs:47-53` (`covers`) | Withdrawal erases only profiles anchored to the session's grants. A profile enrolled in the session but re-anchored by reactivation under another session's grant, or one whose anchor no longer exists, is **not** erased (P2), whereas `end_session` of that session would erase it. | Plan §11 reading ("profiles under it") is ambiguous. This matches the owner's wording but is undocumented. | State the anchor-based boundary in VR-08 and the handoff, or also cover `rec.session == session`. |
| C-6 | Info | `lifecycle/enroll.rs:590-616` | An enrollment call that itself observes the withdrawal ends `Failed{NotAuthorized}`, not `Revoked` (P5). The `apply_withdrawals` rustdoc says enrollments end `Revoked`. | Status label only; samples are discarded. | Note it in the rustdoc, or treat a consent `Revoked` denial as `Revoked` in `end_for_denial`. |
| C-7 | Info | `lifecycle/mod.rs:617-620` | `revoke_grant`, `end_session` or `erase_subject_data` called after a recorded withdrawal report `already_revoked: true` or 0 erased, because `lock()` already did the work (P3). | The host report undercounts; the audit is correct. | Document. |
| C-8 | Low | `docs/phases/phase-8-handoff.md:6-9`, `:140-156` | The handoff "Code state" still names `4062ac8` and says "Later commits change documentation and evidence only", which is false since `b4f0d7a`. The evidence index (§5, X-04) has no row for the A-1 fix and its evidence at `b4f0d7a`. | Handoff and evidence-index accuracy (X-04, X-06) for the closure. | Update the code state to `b4f0d7a` (or the closure SHA). Add an A-1 evidence row (`lifecycle_consent_withdrawal.rs`, `evidence/phase-8-9/{verify-a1,msrv-a1,a1-mutations}.txt`, this re-check). |
| C-9 | Info | `tests/lifecycle_compare.rs:394`; `phase-8-progress.md:673` | A-7's test rename was not done, while the ledger says A-3 to A-7 are corrected. | Ledger precision. | Rename the test or say A-7 is partly done. |
| C-10 | Info | `lifecycle/profiles.rs:35-37` | The module doc still claims a failing record is always "blocked and reported"; `list_profiles` skips silently (A-8, recorded). | Doc mismatch (already in the register). | Narrow the sentence when A-8 is decided. |
| C-11 | Info | `ARCHITECTURE.md:95-99` | The inserted `ce-voice` box sits in the facade's vertical connector path, so the facade's re-export line visually ends at `ce-voice` and `ce-orchestrate`'s `▼` has no stem. | Diagram readability. | Place `ce-voice` beside the stack, or add a connector. |
| C-12 | Info | `docs/architecture/voice.md:198-206`; `evidence/phase-8-9/msrv-a1.txt` | VR rows are out of order (VR-08/09 before VR-07). The MSRV evidence has no toolchain line. The host-level list omits `grant_status`. | Cosmetic and evidence. | Reorder; include `rustc --version` in the evidence. |
| C-13 | Info | `lifecycle/profiles.rs:957` | `sweep` now fails on `grants.ids()` before retention expiry (previously the grant read came after profile processing). | One failed sweep skips retention handling under a grant-store fault. | Optional: poll after the retention loop, or tolerate the error there. |

No Critical, High or Medium finding.

## 8. Limitations of this re-check

* Single x86_64 Linux host. Cross targets are compile-only. No CI run consulted.
* Concurrency evidence: code reading, the existing deterministic gate tests, and my two gated probes (P8, P9). No model checking.
* Mutations: 13, focused on the new code; not exhaustive. I did not re-run the audit's 9 authorization mutations or the 8.7/8.8 sets.
* The owner decision B text and the constraints were taken from the task brief and the repository, not confirmed with the owner.
* The A-2 behaviour (VR-09) was checked by code reading against the audit's probe, not re-probed.

## 9. Disposition for Phase 8 closure

**ACCEPTED WITH LIMITATIONS.**

**Justification.**
* The only material audit finding, A-1 (Medium), is resolved in substance. On an explicit `ConsentState::Revoked`:
  * the lifecycle revokes the session's grants through the existing, reviewed `revoke_grant`/`run_erasure` path;
  * profiles anchored to those grants move to `Revoked` and their records and values are removed and verified;
  * enrollments end and in-flight results are discarded (P8, P9);
  * all of it is audited;
  * it takes effect at the next lifecycle call or at `sweep`, and access is denied at once.
* `Denied`, `Unknown` and consent-source errors still only deny, so fail-closed behaviour is preserved. The `withdrawn` set is bounded, and no caller can trigger another session's erasure (R7 killed).
* Applying the erasure at the start of every critical section introduces no new interleaving. It is equivalent to a host `revoke_grant` immediately before the operation, which all operations already tolerate. No re-entrancy, stale write-back or resurrection path was found.
* There is no public API change and no dependency change.
* Every gate reproduces exactly: `verify.sh` exit 0 (581/0/7, 588/0/7, voice 130, Phase 3–7 51, `cargo deny` ok, 5 compile-only targets), MSRV 581/0/7, and lifecycle release 41/0/0 ×3.
* The remaining findings are Low or Info: a test gap (C-1), retention-only edge cases with access still denied (C-2, C-3, C-5), and documentation precision (C-8 and the rest). None of these reopens unauthorized access. I judge none material for closure, but C-1, C-2 and C-8 should be fixed or recorded before the closure document is signed.

**Standing accepted limitations carried into closure:**
* VR-01 (comparison is extraction-equivalent);
* VR-02 (1:1 verification primitive);
* VR-03 (library calls enforce no grant);
* VR-04 (FNV not tamper-proof, D7);
* VR-05 (no job service, D5 deferred, no slot);
* VR-06 (synthetic evidence only);
* VR-07 (clipping and SNR);
* VR-08 timing semantics (erasure at the next call or `sweep`; hosts must sweep);
* VR-09 / A-2 (use-limited anchor grant);
* A-8 (`list_profiles` integrity skip);
* F88-1;
* R-1 (revocation single-critical-section invariant, review-only; now shared by `revoke_locked`);
* R-2, R-4…R-6;
* compile-only cross targets;
* the owner exclusions: no persistence, budgets, rate limits or rounding, and no profile-to-profile or cross-subject comparison;
* this re-check's Low findings C-1, C-2, C-3, C-5 and C-8 until fixed or recorded.
