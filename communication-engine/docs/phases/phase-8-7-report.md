# Phase 8.7 report: lifecycle comparison integration

* **Branch:** `claude/youthful-cannon-l2se16` (local only).
* **Baseline:** `6647091` (Phase 8.6), clean tree, `origin/main` at
  `12456ab`.
* **Status:** Stage C implemented (`9cb78e5`). Stage D found F-1–F-3;
  all three are remediated (§11). **Not accepted:** acceptance needs a
  fresh independent re-review. The `cargo deny` advisories gate is fixed
  (§11).

## 1. How this phase ran

* **Scope divergence from the original plan.** `phase-8-plan.md` §18 named
  8.7 "runtime integration" (the D5 job service). The owner re-scoped 8.7
  to **lifecycle comparison integration**. Runtime and job-service work is
  **deferred to a later phase**.
* **Stage A (reconnaissance)** found a genuine gap. The open decision
  recorded in `phase-8-5-report.md` §25.1 was a lifecycle comparison
  operation that serves the `compare` scope.
* **Stage B (design)** proposed the operation. Its security amendment
  showed the following, and the owner then chose Option 2 together with
  decisions M1, `Comparator::decide`, no budget, and acknowledgement of the
  1:1 primitive:
  * against a caller-held probe, precise scores reconstruct the stored
    vector in 32 crafted queries;
  * comparison is therefore **extraction-equivalent**;
  * provenance and budgets cannot remove that exposure.
* **Stage C (this commit)** implements exactly those decisions.

## 2. What changed

| File | Change |
|---|---|
| `ce-core/src/voice/representation.rs` | `RepresentationMeta::fingerprint()`: FNV-1a over all metadata, reads no value. `RepresentationSummary.meta_fingerprint`, set by `summary()`. |
| `ce-core/src/voice/event.rs` | `VoiceEvent::ProfileCompared { profile }` (`"profile_compared"`), additive; the enum is non-exhaustive |
| `ce-voice/src/similarity.rs` | `Comparator::decide(a_meta, b_meta, max_dims)`, a required trait method. Cosine implements it with the existing `decide_comparison` call, and `compare` now calls `self.decide`. Adds `Debug for dyn Comparator`. |
| `ce-voice/src/scripted.rs` | the same for `ScriptedComparator` |
| `ce-voice/src/lifecycle/policy.rs` | `SERVED_SCOPES` gains `Compare` (6 entries), documented as never sufficient alone. **This is an intentional change to the 8.4 policy.** |
| `ce-voice/src/lifecycle/mod.rs` | required `LifecycleDeps.comparator: Arc<dyn Comparator>`, stored on `VoiceLifecycle`; `LifecycleDeps::in_memory` takes a `comparator` parameter; module docs (scope table, exposure) |
| `ce-voice/src/lifecycle/profiles.rs` | `check_record` split into `check_metadata` (no values; includes the metadata fingerprints) and `check_values`; `load` now calls `load_checked(.., verify_values: true)`; `integrity_failed` helper; **`compare_with_profile`** |
| `ce-voice/tests/common/mod.rs` | `harness_full` (injected comparator); `Faults.corrupt_meta` |
| `ce-voice/examples/lifecycle_bench.rs` | passes `CosineComparator` |
| `ce-voice/tests/lifecycle_compare.rs` | 13 new tests at `9cb78e5`; 17 after the remediation (2 race tests replaced, 6 added; §11) |
| `docs/architecture/voice-comparison.md` | `decide` in the interface; new §11 (lifecycle comparison: authorization, order, integrity, comparator, audit, residual exposure) |
| `scripts/verify.sh` | voice step label only (8.2–8.7) |

**Unchanged behaviour of existing operations.** The full `load` still
checks metadata and values before refresh, as in 8.4. (`compare_with_profile`
uses the metadata-only load instead; see §4 and the F-1 correction in §11.) `check_record` =
`check_metadata` + `check_values`, and the new metadata checks are a subset
of the old full summary equality. All 8.1–8.6 suites pass unmodified.

## 3. Metadata fingerprint (M1)

* **Coverage.** `RepresentationMeta::fingerprint` = FNV-1a over the
  metadata's debug form (`repr.meta.v1|…`). That covers:
  * schema, kind, dims, normalization;
  * provenance (adapter, version, implementation, locality, config
    fingerprint);
  * source speech, quality, data class;
  * extraction fingerprint and source format.

  A test changes each of 10 fields and sees the fingerprint change, and
  shows it does not depend on the values.
* **Verification.** The summary carries it, and the profile's content
  fingerprint covers the summaries. So `check_metadata` verifies the stored
  descriptor without reading a value; a mismatch blocks the profile.
* **Limits.** FNV detects **accidental corruption only**: no tamper
  protection and no cryptographic claim (D7). No dependency was added.

## 4. Operation and ordering

`VoiceLifecycle::compare_with_profile(ctx, profile, probe) -> Result<ComparisonOutcome, CeError>`
runs under the commit lock:
1. authorize `compare`, then `extract_representation` (one use);
2. metadata-only load (blocked check, subject check, `VoiceProfile::validate`, metadata fingerprints; a failure blocks);
3. refresh (retention, anchor); a suspension write-back first fully verifies the record, and a failure blocks it and writes nothing (F-1, §11);
4. `Active` required;
5. select the stored representation by the probe's kind (none: `Refused { kind_mismatch }`);
6. `Comparator::decide` on metadata (incompatible: `Refused`, no stored value read);
7. `check_values` (a failure blocks);
8. `Comparator::compare`;
9. audit `ProfileCompared`.

No adjustment to the approved order was needed.

## 5. Authorization and exposure

* **Scopes:** both `compare` and `extract_representation` are required, on
  the same grant, for the same subject. Neither alone suffices.
* **Unchanged:** grant use (once per call), consent, purpose, expiry and
  revocation semantics.
* **Exposure (documented in code, the contract doc and a test that checks
  them):**
  * comparison is extraction-equivalent: 32 crafted probes reconstruct the
    stored vector;
  * `compare` alone is never sufficient and is not least-privilege;
  * no budget, rate limit or rounding (deferred by owner decision);
  * grant `max_uses` caps one grant only;
  * the bounded audit ring does not prevent probing;
  * in a host's hands the operation is a 1:1 verification primitive;
  * CE returns an uncalibrated measurement and makes no identity decision
    (no thresholds, ranking or authentication).

## 6. Audit and privacy

* `ProfileCompared` carries only `profile`. It is emitted for every
  completed comparison, compared or refused.
* Denials keep their `Authorization` records.
* Tests check that no audit record contains:
  * the score, or a `values` or `score` key;
  * a rate, `sample_rate` or reason name;
  * the subject reference.
* Stored values and metadata are never returned.

## 7. Tests

`lifecycle_compare.rs`, 13 tests at `9cb78e5` (the remediation in §11 replaced 2 and added 6, giving 17):

| Test | Proves |
|---|---|
| `both_scopes_are_required_and_each_call_uses_the_grant_once` | `compare` alone, `extract_representation` alone, and other scopes are denied (with the right audited reason, before any decision); one use per call (`max_uses` 2 then exhausted); revocation and consent withdrawal deny |
| `another_subject_cannot_compare_and_cannot_tell_the_profile_exists` | another subject's request is indistinguishable from an unknown id |
| `the_injected_comparator_does_the_comparison_and_the_result_is_unchanged` | the outcome equals `CosineComparator.compare` bit for bit; `UncalibratedMeasure`; `decide` agrees with `compare`; an injected scripted comparator is the one consulted |
| `refusals_and_errors_are_typed_and_refused_pairs_are_never_compared` | rate, layout, version and kind refusals with `compare` never called; missing source and oversized dims give typed faults; NaN, ±∞, zero, `f32::MAX`, non-unit and count mismatches are `representation_invalid`; no blocking or version change |
| `incompatible_probes_never_reach_corrupted_stored_values` | value-corrupted store plus incompatible probe: `Refused` and **not blocked** (values unread); compatible probe: `integrity_mismatch`, blocked, comparator never run |
| `stored_metadata_corruption_is_caught_before_any_decision` (named `…_tampering_…` until 8.9; FNV detects corruption, not tampering) | metadata corruption gives `integrity_mismatch` + blocked, with `decide` never called; the full load catches it too |
| `the_metadata_fingerprint_covers_every_descriptor_field` | coverage (10 fields), independence from values |
| `only_active_profiles_can_be_compared` | explicit suspension, anchor-expiry suspension, reactivation, session-end erasure |
| `retention_expiry_erases_before_any_comparison` | a temporary profile past its TTL is erased and unavailable |
| `concurrent_revocation_is_linearizable` | *(removed in remediation, F-2)* free-running threads; it could pass without any interleaving being exercised |
| `comparisons_racing_an_update_see_one_whole_version` | *(removed in remediation, F-2)* same weakness |
| `comparison_audit_records_carry_only_the_profile_id` | event shape `{voice_event, profile}`; denials audited; no score, values, rates, reasons or subject in audit records |
| `the_documented_contract_states_the_exposure_honestly` | the contract doc and policy text contain each required statement |

**Mutation check.** I removed each property in turn; all were caught. (Stage D: this check did not cover the refresh write-back or the lock scope; see §11.)
* metadata-fingerprint check;
* `extract_representation` requirement;
* value check moved before the decision;
* value check skipped;
* `Active` requirement;
* `compare` served (caught by the compiler through the array length, not
  by an assertion).

## 8. Verification

Results recorded at `9cb78e5`, before the remediation and the lockfile
update. Current results are in §11 and `phase-8-7-review.md`.

| Gate | Command | Result |
|---|---|---|
| Full gate | `scripts/verify.sh` | exit 0, "all gates passed" (9 min 31 s) |
| Format, clippy (all targets and features, `-D warnings`), rustdoc (`-D warnings`), smoke examples, Phase 3–7 gates | verify | ok |
| Tests, default features | verify | **558 passed, 0 failed, 7 ignored** (8.6: 545 + 13 new) |
| Tests, all features | verify | **565 passed, 0 failed, 7 ignored** |
| Ignored | — | the 7 pre-existing Phase 7 audit reproductions, unchanged |
| Voice step | release `ce-voice` tests, `voice_bench`, `lifecycle_bench` | 107 passed; benchmarks ran |
| MSRV | `cargo +1.85.0 test --workspace --all-targets` | **558 passed, 0 failed, 7 ignored** |
| MSRV, all features | `cargo +1.85.0 check --workspace --all-targets --all-features` | ok |
| Cross targets | verify | iOS, Android, Windows MSVC, macOS and wasm32: 5 `cargo check` runs, **compile only**, none skipped; no runtime testing on them |
| Licences and advisories | `cargo deny` | advisories, bans, licenses and sources all ok |
| Repeated runs | `lifecycle_compare`, `lifecycle_profiles`, `lifecycle_erasure`, `comparison_contract`, `compatibility` in release ×10 | 10/10 clean, 52 tests each |
| Dependencies | `Cargo.lock` | unchanged; no dependency added |
| Not run | Talktual gates | no Talktual or bridge code changed |

## 9. Residual risks and limitations

* **Extraction-equivalent exposure (§5)**, by design and owner decision.
  The safe default for hosts is to grant `compare` only where
  `extract_representation` would be granted anyway.
* **Integrity strength:** FNV detects corruption, not tampering.
* **Lock duration:** comparison runs under the commit lock; work is
  O(dims ≤ `max_representation_dims`).
* **Compatibility:**
  * `LifecycleDeps` has a new required field and `in_memory` a new
    parameter (2 internal call sites updated);
  * `Comparator` has a new required method (both in-tree implementations
    updated);
  * `RepresentationSummary` has a new field (one constructor).
  * `RepresentationSummary` and `VoiceProfile` JSON from before 8.7 lacks
    `meta_fingerprint` and fails to deserialize; profiles are never
    persisted, so no data is affected.
* **Evidence:** synthetic only; no biometric accuracy claims.

## 10. Deferred

Deferred to later phases:
* runtime and job-service integration (D5, the original 8.7);
* comparison budgets, rate limits or rounding;
* audio-derived probes;
* profile-to-profile, cross-subject and multi-grant comparison;
* cryptographic integrity.

Phase 8.8 has not started.

## 11. Stage D remediation (F-1, F-2, F-3)

Stage D (an independent review) found three issues. Root causes, fixes,
tests and evidence are in `phase-8-completion-status.md` §2–§3.

* **F-1 (integrity).** The metadata-only load in `compare_with_profile`,
  followed by an anchor-grant suspension in `refresh`, wrote back stored
  values that had never been verified; `sweep` did the same (before 8.7).
  Fix: `refresh` fully verifies the record before any suspension write.
  A failure blocks the profile, audits `integrity_mismatch` and writes
  nothing. 4 regression tests.
* **F-2 (evidence).** The two race tests in §7 used free-running threads
  and could pass without any interleaving. They are replaced by 2 tests
  with 4 deterministic, gate-held schedules. Mutation: removing the F-1
  check and releasing the lock before the comparator are both caught.
  No mutation was demonstrated for the update-race schedule 2.
* **F-3 (docs).** Corrected the status claims, the description of refresh
  and the overstated evidence (§2, §4, §7 above; `voice-comparison.md`
  §11; `phase-8-progress.md`).

**Verification after remediation:**

| Check | Result |
|---|---|
| Tests, default features | 562 passed, 0 failed, 7 ignored |
| Tests, all features | 569 passed, 0 failed, 7 ignored |
| MSRV 1.85.0 | 562 passed, 0 failed |
| Release ×10 | clean |
| `scripts/verify.sh` | fails only at `cargo deny` advisories (below) |

**Advisory gate.** New RustSec advisories (`serde_json`) and yanked
crates (`serde`, `serde_core`, `serde_derive`, `pin-project-lite`) were
published after `9cb78e5`. Patch bumps fix them. They were proven only
in a scratch copy and need owner approval.

The owner approved the update; it is applied, and `scripts/verify.sh` now
exits 0 with every gate passing.

**Status:** not accepted. Acceptance needs a fresh-context independent
re-review.
