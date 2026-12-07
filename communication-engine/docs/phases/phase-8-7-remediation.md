# Phase 8.7 remediation: Stage D findings F-1 to F-6

* **Baseline:** `9cb78e5` (Phase 8.7 Stage C), which is `origin/main`.
  Working branch `claude/wizardly-galileo-5tgys8`, fast-forwarded to
  `9cb78e5`, clean tree before any change.
* **Source of the findings:** the Stage D review of `9cb78e5`. It was
  produced in an earlier session and never committed; the owner supplied
  its text. It was a self-review under an adversarial brief, not an
  independent review.
* **Status: remediation implemented and verified locally. Phase 8.7 is not
  accepted.** Independent re-review and Stage E remain (§9).
* **Independence caveat:** this remediation was written by the same kind
  of agent that wrote Stage C and Stage D. The compensating evidence is
  that every new test was shown to fail against the defective code
  (mutation runs, §6).

## 1. Findings and disposition

| Finding | Severity | Disposition |
|---|---|---|
| F-1 comparison refresh writes back an unverified record | medium | **Fixed** (§2). A second instance, in `sweep`, was found and fixed |
| F-2 race tests do not exercise their races | low | **Fixed** (§3): 13 deterministic interleaving tests |
| F-3 inaccurate status and documentation | low | **Fixed** (§4), with correction notes rather than silent rewrites |
| F-4 grant use consumed when a call then fails | info | **Documented** (`voice-comparison.md`, `compare_with_profile` docs) |
| F-5 comparator runs under the commit lock | info | **Documented** (`Comparator` trait docs, `voice-comparison.md`) |
| F-6 metadata fingerprint hashes `Debug` output | info | **Documented** as a precondition for any future persistence |

Accepted residual risks from Stage B/D are unchanged: reconstruction
(comparison is extraction-equivalent), no comparison budget, audit-ring
limits, and the 1:1 verification primitive.

## 2. F-1: no unverified write-back

### Root cause

`refresh` (8.4) persists a suspension when an Active profile's anchor
grant has expired or run out: it clones the record, bumps the version,
re-seals it and calls `ProfileStore::replace` with the values the record
holds. In 8.4 every caller verified those values first. Phase 8.7 added a
metadata-only load (`load_checked(.., false)`) for comparison, and its
refresh wrote back values that had never been checked. A transient read
corruption then became permanent, re-versioned and re-sealed.

Reconnaissance found the same write in **`sweep`** (Phase 8.4), which
refreshed every stored record with **no integrity check at all**, not
even metadata. Stage D did not report it. The new tests show that sweep
persisted records with corrupted values and with corrupted metadata.

### Invariant

Data that has failed, or has not passed, the full integrity check
(metadata and values) is never written to the profile store by a read, a
comparison or housekeeping. Integrity failures follow the existing 8.4
policy: the profile is blocked and reported (`voice.integrity_mismatch`).
Nothing is repaired, normalized or silently erased.

### Change (`ce-voice/src/lifecycle/profiles.rs`)

`refresh` takes a `RefreshWrite` that says whether its suspension write
may happen:

| Caller | Mode | Behaviour |
|---|---|---|
| `load` (every 8.4 read and mutation) | `Verified` | unchanged: values were checked before refresh |
| `list_profiles` | `Verified` | unchanged: `check_record` runs first |
| `compare_with_profile` (metadata-only load) | `Never` | the suspension is applied **in memory only**: same version, nothing re-sealed, nothing stored, nothing audited. The comparison is refused (`ProfileNotActive`) without reading stored values, as the approved order requires. The next full load verifies and persists the suspension |
| `sweep` | `VerifyFirst` | runs the full check before writing; a failure blocks and reports the profile, and the sweep continues with the next record |

Erasure (retention ended, anchor revoked) is unchanged on every path: it
removes the record, which existing policy permits whatever the values
hold. `integrity_failed` now takes an optional correlation id so that
sweep (which has no request) can report.

**Approved design deviation, stated:** the Stage B design gave the
comparison "refresh effects, as with other reads". A comparison can no
longer persist a suspension. Stage D offered two remedies, "verify the
stored values before any refresh write, or skip the write-back". Skipping
was chosen for the comparison path because verifying would read stored
values before the decision, which the approved order forbids. Sweep
verifies, because it is housekeeping and must make progress.

No public API changed. `SweepReport` is unchanged (a blocked record is
counted in `LifecycleStatus.blocked`, as before).

### Tests (`tests/lifecycle_compare_integrity.rs`, 8 tests)

| Test | Proves |
|---|---|
| `a_comparison_never_writes_back_an_unverified_record` | Stage D experiment E1. Transient value corruption plus an expired anchor: the comparison is refused, **zero store writes**, no suspension audited, nothing blocked. A later clean full read verifies, persists the suspension (one write, version 2), and the reactivated values equal the enrolled ones |
| `persistent_value_corruption_is_blocked_by_the_next_full_read_not_persisted` | persistent corruption: the next full read blocks (8.4 policy), zero writes |
| `corrupted_metadata_with_an_expired_anchor_is_blocked_before_any_write` | metadata corruption is blocked before refresh; zero writes |
| `refusals_comparisons_and_comparator_errors_never_write` | refusals, scored comparisons, value-corrupted refusals and integrity blocks, and an injected comparator **error**, all write nothing. A following authorized update commits exactly one write from version 1 |
| `the_comparison_still_erases_on_retention_and_revocation_as_before` | erasure semantics unchanged |
| `sweep_never_writes_back_an_unverified_record` | the sweep instance: value corruption plus an expired anchor is blocked and reported (`profile_update_refused`, `integrity_mismatch`), not suspended; zero writes; later sweeps skip it |
| `sweep_blocks_corrupted_metadata_and_still_suspends_clean_records` | metadata corruption is blocked; a clean record is still suspended with exactly one write (8.4 behaviour preserved) |
| `listing_never_writes_back_an_unverified_record` | listing skips corrupted records and writes nothing |

The test harness counts every successful profile-store mutation
(`Faults::profile_writes`), so "zero writes" is observed, not inferred.

## 3. F-2: deterministic race tests

The original tests (`concurrent_revocation_is_linearizable`,
`comparisons_racing_an_update_see_one_whole_version`) are kept unchanged
and labelled **stress tests only**: Stage D showed their race windows were
not reliably hit.

`tests/lifecycle_compare_races.rs` (13 tests) forces each interleaving.
A gated comparator holds a comparison inside `Comparator::compare`, by
which point authorization, the load, refresh, the `Active` check, the
decision and the value check have all run under the commit lock. The
mutation is issued from another thread, then:
1. it must not complete while the comparison is held (a bounded 300 ms
   wait: the only timing-based assertion, and it can fail only if the lock
   were missing);
2. the comparison returns exactly the pre-mutation outcome;
3. in the audit log, the comparison's own records (its two authorizations,
   then `ProfileCompared`) precede every record of the mutation, and the
   mutation's records follow;
4. the mutation then takes effect, and a later comparison sees it.

| Interleaving | Mid-comparison | Mutation first |
|---|---|---|
| update | `update_issued_mid_comparison_waits_and_the_comparison_sees_the_old_version` | `comparisons_during_an_update_in_flight_see_the_old_version_then_the_new` (update held in the real analyzer, outside the lock) |
| anchor-grant revocation | `anchor_revocation_mid_comparison_is_serialized_after_it` | `anchor_revocation_first_makes_the_profile_unavailable` |
| comparer's grant revocation (gap noted by Stage D) | `revoking_the_comparers_grant_mid_comparison_is_serialized_after_it` | covered by 8.7 `both_scopes_are_required…` |
| consent withdrawal | `consent_withdrawal_mid_comparison_is_serialized_after_it` | covered by 8.7 `both_scopes_are_required…` |
| suspension | `suspension_mid_comparison_is_serialized_after_it` | `suspension_first_refuses_the_comparison` |
| blocking (integrity failure found by another read) | `blocking_by_a_full_read_mid_comparison_is_serialized_after_it` | covered by `lifecycle_compare_integrity.rs` |
| erasure | `erasure_mid_comparison_is_serialized_after_it` | `erasure_first_makes_the_profile_unavailable` |
| session end | `session_end_mid_comparison_is_serialized_after_it` | covered by 8.7 `only_active_profiles_can_be_compared` |
| refresh vs mutation | `a_comparisons_refresh_never_races_an_update_into_a_lost_or_corrupt_write`: the anchor expires while an update is analysing; the comparison's refresh writes nothing; the update's own commit persists the verified suspension (exactly one write) and is refused; the values stay the enrolled ones | — |

The consent case is weaker than the others: consent is read only at
authorization, so the test shows that withdrawal does not affect a
comparison already past authorization, and does affect the next call.

## 4. F-3: documentation

| Location | Before | After |
|---|---|---|
| `phase-8-progress.md`, stage table, 8.7 row | "**done, verified**" | "not accepted", with the actual stage status, plus a correction note |
| `voice-comparison.md`, order step 3 | "refresh (erase or suspend), unchanged from 8.4" | the actual behaviour (suspension in memory only, never written), plus a correction note naming the Stage C inaccuracy |
| `phase-8-7-report.md` | — | a dated status-update bullet pointing here; the Stage C text is otherwise left as written |

New sections in `voice-comparison.md`: comparator constraints (F-5),
concurrency (the linearizability claim and where it is tested), write
behaviour (F-1), the grant-use rule (F-4) and the fingerprint-encoding
note (F-6). The module docs of `profiles.rs` state the no-unverified-write
rule.

## 5. Files changed

| File | Change |
|---|---|
| `crates/ce-voice/src/lifecycle/profiles.rs` | `RefreshWrite`; refresh guarded; sweep verifies; `integrity_failed` takes a correlation; docs |
| `crates/ce-voice/src/similarity.rs` | `Comparator` docs (F-5) |
| `crates/ce-voice/tests/common/mod.rs` | `Faults::profile_writes` counter; `Gate::pass` made public for test comparators |
| `crates/ce-voice/tests/lifecycle_compare.rs` | the two old race tests labelled stress-only (comments only; no assertion changed) |
| `crates/ce-voice/tests/lifecycle_compare_integrity.rs` | new, 8 tests (F-1) |
| `crates/ce-voice/tests/lifecycle_compare_races.rs` | new, 13 tests (F-2) |
| `docs/architecture/voice-comparison.md` | F-1, F-3, F-4, F-5, F-6 |
| `docs/phases/phase-8-progress.md` | F-3 and the remediation summary |
| `docs/phases/phase-8-7-report.md` | status-update bullet |
| `docs/phases/phase-8-7-remediation.md` | this report |

No dependency, `Cargo.lock`, `ce-core` contract, consent, authorization,
retention or erasure semantics changed.

## 6. Mutation evidence (run on this tree)

| Mutation | Result |
|---|---|
| F-1 fix reverted (`profiles.rs` from `9cb78e5`) | `lifecycle_compare_integrity`: **4 of 8 fail** (the comparison write-back, persistent corruption, both sweep tests). The 4 that pass test properties that were already correct (refusals, erasure, listing, metadata on the comparison path). `lifecycle_compare_races`: **1 fails** (the refresh-vs-update test) |
| commit lock released before `Comparator::compare` (fix kept) | `lifecycle_compare_races`: **8 of 8 mid-comparison tests fail**. The two original stress tests **still pass**, confirming Stage D's F-2 |

Each mutation was applied to a copy and reverted; the tree was restored and
re-checked afterwards.

## 7. Verification

Run on 2026-12-07 on the remediated tree (Linux x86_64, stable 1.97.0,
MSRV 1.85.0). The container was fresh, so the cross targets, the 1.85.0
toolchain, `cargo-deny` 0.22.3 and the system ALSA headers
(`libasound2-dev`, needed by the all-features `cpal` build) were installed
first. None of these is a project dependency; `Cargo.lock` is unchanged.

| Gate | Command | Result |
|---|---|---|
| Format, clippy (all targets and features, `-D warnings`), rustdoc (`-D warnings`), smoke examples, Phase 3–7 evaluation gates | `scripts/verify.sh` | all passed |
| Tests, default features | `verify.sh` | **579 passed, 0 failed, 7 ignored** (8.7 Stage C: 558 + 21 new) |
| Tests, all features | `verify.sh` | **586 passed, 0 failed, 7 ignored** |
| Ignored | — | the 7 pre-existing Phase 7 audit reproductions, unchanged |
| Voice step (release `ce-voice` tests, `voice_bench`, `lifecycle_bench`) | `verify.sh` | 128 passed; both benchmarks ran |
| Cross targets | `verify.sh` | iOS, Android, Windows MSVC, macOS, wasm32: 5 compile-only checks, none skipped |
| Dependency policy | `cargo deny check` (in `verify.sh`) | bans, licenses, sources **ok**; **advisories FAILED** (see below). `verify.sh` therefore exited 1 at its last step |
| MSRV | `cargo +1.85.0 test --workspace --all-targets` | **579 passed, 0 failed, 7 ignored** |
| MSRV, all features | `cargo +1.85.0 check --workspace --all-targets --all-features` | ok |
| Repeated | `lifecycle_compare`, `lifecycle_compare_integrity`, `lifecycle_compare_races`, `lifecycle_profiles`, `lifecycle_erasure`, `comparison_contract`, `compatibility`, release ×10 | 10/10 clean, 73 tests each |
| Talktual gates | — | not run: no Talktual or bridge code changed |

### Advisory failure (pre-existing, not caused by this change)

`cargo deny` now reports advisories published after the Stage C commit,
against the unchanged `Cargo.lock`:
* **RUSTSEC-2026-0649** and **RUSTSEC-2026-0650**, `serde_json 1.0.154`
  (RawValue validation; stack overflow through a crafted RawValue key). No
  `RawValue` use was found in the workspace sources. Exploitability was not
  assessed further.
* `pin-project-lite 0.2.18` is **yanked** (transitive, through `cpal`'s
  web dependencies).

The baseline `9cb78e5` has the same lock file and would fail the same way
today. Fixing it means updating dependency versions (`cargo update -p
serde_json -p pin-project-lite`), a dependency change that needs the
owner's approval. **It was not done.** Until it is, the full gate does not
pass.

## 8. Residual risks and limitations

* The F-1 fix relies on every write path choosing its `RefreshWrite`
  correctly. There are four callers; each is covered by a test. A new
  caller must choose explicitly (the parameter has no default).
* Integrity remains FNV-based: accidental corruption only, no tamper
  protection (D7).
* The "held" assertion in the race tests uses a bounded wait. With a
  correct lock it never fails; it is the one timing-dependent check.
* A comparison against a profile whose anchor has expired no longer
  persists the suspension. Until a full read or sweep runs, the store
  still says `Active` (the effective status is computed on every access,
  so no operation can act on it as active).
* Evidence remains synthetic; no biometric accuracy claim.
* Extraction-equivalent exposure, no budget, audit-ring limits and the 1:1
  primitive are accepted by owner decision and unchanged.

## 9. What remains before Phase 8.7 can be accepted

1. **Independent re-review** of this remediation (the owner's separate
   review).
2. **Stage E.** The repository does not define Stage E. The Stage D text
   mentions "Stage E readiness" but no document states what Stage E
   contains (the owner's Phase 8.7 authorization, which presumably did,
   was never committed). It is not started here, and its content is not
   invented.

## 10. Phases 8.8 and 8.9: specification status (not started)

The only repository definition is `phase-8-plan.md` §18: "8.8 hardening,
evaluation, docs → 8.9 audit/handoff". Nothing else specifies them. No
authorization document for either was committed (8.4–8.7 each had one,
supplied by the owner, and only summarized in the ledger).

That one line is also inconsistent with what Phase 8 became:

| Plan §18 assumed by 8.8 | Actual state |
|---|---|
| 8.5 similarity **and consistency** | similarity done (8.5/8.6); consistency (`verify_consistency`) not implemented; its scope is `restricted` |
| 8.6 creation contracts **and scripted creator** | 8.6 became comparison semantics; creation exists only as 8.1 contracts; no creator |
| 8.7 **runtime integration** (D5 job service, facade, `EventPayload`) | deferred by the owner "to a later phase", unnamed; nothing in the runtime or facade references voice |
| §15 evaluation → `phase-8-evaluation.md` and a pinned gate in `verify.sh` | neither exists |

So "hardening, evaluation, docs" could mean hardening only what exists
(the `ce-voice` library and lifecycle), or could be meant to absorb the
deferred runtime, consistency and creation work first. The plan's §15
evaluation is the only part with a written specification. Choosing
between these is an owner decision, so 8.8 and 8.9 were not started.

Also needed before 8.8: the advisory failure (§7) blocks a passing gate.
