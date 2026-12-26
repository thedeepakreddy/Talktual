# Phase 8.8 report: hardening, evaluation and documentation

* **Scope source:** `phase-8-plan.md` §18 ("8.8 hardening, evaluation,
  docs"), §15 (evaluation plan), §5 (`eval` module), §14 (testing
  matrix), §12 (threat model) and §19 (risk register).
* **Requirement ids:** E-, T-, H- and DOC- in `phase-8-traceability.md`.
* **Baseline:** `53e3972` (8.7 Stage E accepted with limitations, on top
  of `c273872`).
* **Not in scope:**
  * D5, the runtime job service: deferred, with no approved slot;
  * owner-excluded items: budgets, rate limits and rounding;
    cryptographic integrity; persistence; profile-to-profile and
    cross-subject comparison; real models or data.

## 1. How this phase ran

1. A traceability matrix was written before any code (gate G0).
2. Each §15, §14 and §12 row was then implemented, or audited against
   code and tests.
3. Gaps found inside the approved architecture were fixed, with tests.
   Gaps that would need an API, dependency or architecture change are
   **recorded for an owner decision, not built**.
4. No dependency was added: `Cargo.toml` and `Cargo.lock` are unchanged
   by 8.8.
5. No public API was changed or removed. The only addition is the new
   `ce_voice::eval` module, which §5 asks for.

## 2. What changed

| Area | Files | Requirement |
|---|---|---|
| Evaluation module | `crates/ce-voice/src/eval.rs` (new), `lib.rs` | E-01…E-14, E-16, E-19 |
| Evaluation report printer | `crates/ce-voice/examples/evaluate_voice.rs` (new) | E-10, E-17 |
| Pinned evaluation gate | `crates/ce-voice/tests/evaluation.rs` (10 tests), `tests/data/evaluation.snapshot.md` | E-18 |
| Serde round trips | `crates/ce-voice/tests/serde_roundtrip.rs` (4 tests) | T-02 |
| `verify.sh` voice step | runs the gate (inside `cargo test --release -p ce-voice`) and the evaluation example | E-18 |
| Evaluation results | `docs/phases/phase-8-evaluation.md` (new) | E-17 |
| Voice architecture | `docs/architecture/voice.md` (new): boundaries, library calls, lifecycle, operations, integrity, audit, bounds, §12 threat model checked against code, commands, residual risks VR-01…VR-07 | DOC-01, H-01, H-04 |
| Doc corrections | `pipeline.rs` module doc; `revoke_grant` invariant doc; `privacy.md` voice section; `phase-8-7-report.md` §2, §7 and §8; `phase-8-completion-status.md` severities; plan §18 "As executed" note; `README.md`; `ARCHITECTURE.md` | H-03, H-06 |
| Ledger | `phase-8-progress.md` | DOC-02 |

## 3. Evaluation (§15)

Full tables and method are in `phase-8-evaluation.md`. Everything is
**synthetic**, generated in code; there is no recording, dataset or
model (E-16).

| ID | Result |
|---|---|
| E-01 | pitch error ≤ 0.097 % across 80–400 Hz at 8, 16 and 48 kHz; 8 kHz is flagged `LowSampleRate` |
| E-02 | pitch error 0.008–0.047 % with jitter up to 4 %, and 0.010 % at every level from 0.01 to 0.9 peak |
| E-03 | monotone degradation with noise, then rejection at 0 dB; SNR is estimated only when the clip has pauses (limitation VR-07) |
| E-04 | full-scale saturation flagged; limiting below full scale not detected (limitation VR-07) |
| E-05 | voiced share within 0.011 of the truth |
| E-06 | silence, white noise, pink noise and a 150 ms burst are all rejected |
| E-07, E-08 | bit-identical repeat output; 7 of 7 malformed copies rejected by the structural `validate` (no tamper detection is claimed, D7) |
| E-09, E-12 | the matrix varies sample rate only (other dimensions: `tests/compatibility.rs`); cross-rate pairs refused (`SampleRateMismatch`); `ce.voice.stats` refuses below 16 kHz by design |
| E-10 | whole-pipeline cost (analysis plus representation): about 2.5, 5.5 and 25.6 ms per audio second at 8, 16 and 48 kHz (one host; not pinned) |
| E-11, E-13 | lowest within-generator score 0.9972 > highest between-generator score 0.9432; all scores `calibrated: false` |
| E-14 | 11 of 11 lifecycle and policy scenarios match the contract |
| E-15 | **n/a**: no creator exists (D6 scripted creator not built after the 8.6 re-scope) |
| E-18 | `tests/evaluation.rs`: byte-for-byte snapshot plus property assertions, run by `verify.sh` |

## 4. Testing matrix audit (§14)

| ID | §14 row | Evidence (test file: tests) | Result |
|---|---|---|---|
| T-01 | Unit | `ce-voice/tests/analysis.rs` (20: DSP features on known-f0 synthetic signals), `lifecycle_policy.rs` (8: policy), `ce-core/tests/voice_contracts.rs` (18: config and contract validation), `voice_lifecycle_contracts.rs` (6: state machines) | covered |
| T-02 | Contract | `voice_contracts.rs`, `voice_compat_contracts.rs` (8), `voice_integrity_contracts.rs` (4); `integrity.rs` (12); `compatibility.rs` (13); `comparison_contract.rs` (6); `analysis.rs::declared_capabilities_are_honest`. **Gap filled:** `serde_roundtrip.rs` (4) round-trips the produced analysis, representation, comparison and lifecycle values, plus the contract types no earlier suite deserialized, through JSON. The list was completed after review finding V-1: `AnalysisRequest`, `ConsistencyReport`/`Verdict`, `CreationResult`, `ArtifactRef`, `ExtensionValue`, `DescriptiveLabel`/`LabelSource`, `DescriptorFault`. | covered; finding F88-1 |
| T-03 | Integration (facade → runtime → worker → events) | no facade method, runtime job or `EventPayload` voice variant exists | **D5** |
| T-04 | Lifecycle | `lifecycle_enrollment.rs` (10), `lifecycle_profiles.rs` (9), `lifecycle_erasure.rs` (11), `lifecycle_policy.rs`, `voice_lifecycle_contracts.rs` (invalid transitions); evaluation E-14 | covered; job transitions are **D5** |
| T-05 | Concurrency | `lifecycle_compare.rs` (17: `f2_*` commit-lock schedules); `lifecycle_erasure.rs` (concurrent erasures, reads racing a deletion); multi-session isolation in `lifecycle_erasure.rs::ending_a_session_…` | covered for the lifecycle; the job pool is **D5**. Limitation R-1 (M4, 300 ms observation) stands. |
| T-06 | Cancellation | `lifecycle_enrollment.rs::cancellation_and_deadlines_…`, `revocation_during_analysis_…`; pipeline cancellation and deadline in `analysis.rs` | covered for enrollment and pipeline; queued, worker, shutdown and restart cases are **D5** |
| T-07 | Fault injection | `tests/common` `FaultyProfiles` and `FaultyGrants`; `lifecycle_erasure.rs::store_failures_…`; `lifecycle_enrollment.rs::a_failed_store_commit_…`; consent-source outage in `lifecycle_policy.rs`; analyzer output validation in `analysis.rs` | covered for stores, policy and adapter output; cooperative timeout (deadline) is covered in `analysis.rs`; adapter panic, a non-cooperative hang, and queue and worker faults are **D5** (there is no worker to supervise them) |
| T-08 | Privacy | `lifecycle_privacy_resources.rs::audit_records_are_operational_and_carry_no_voice_or_personal_data`; `lifecycle_erasure.rs` (verified erasure, Phase 1 erasure contract); `lifecycle_policy.rs` (unauthorized access, revocation, expiry); `voice_contracts.rs::characteristic_ids_are_namespaced_and_sensitive_inferences_are_prohibited`; `lifecycle_compare.rs` audit tests | covered; events, health and metrics are **D5** (no voice events exist) |
| T-09 | Resource | `lifecycle_privacy_resources.rs` (bounded audit, tombstones, pending updates, saturation, limit validation); `lifecycle_policy.rs::grant_capacity_…`; `lifecycle_enrollment.rs::duplicates_capacity_and_expiry_…` | covered for the lifecycle; queue, concurrency and abandoned accounting are **D5** |
| T-10 | Regression | `scripts/verify.sh`; MSRV 1.85; Talktual gates are not affected (no Talktual or adapter change) | run (§7) |
| T-11 | Cross-platform | `verify.sh`: 5 targets, compile-only | run (§7) |
| T-12 | Repeated | voice suites repeated in release (§7) | run (§7) |

## 5. Hardening findings (H-03)

| ID | Severity | Finding | Disposition |
|---|---|---|---|
| F88-1 | Low | `serde_json` without its `float_roundtrip` feature can parse an `f64` back a few ulps off. Representation values are `f32` and round-trip exactly. Affected: `f64` fields in analysis results, comparison scores and the profile's characterization. **For the produced measurement values tested**, the drift is at most 1 ulp, and a value reaches a fixed point after one round trip. **These are not general properties:** the reviewer's experiment with arbitrary `f64` bit patterns found drift of up to 2 ulps, and values that drifted again on a second trip (review V-2, `evidence/phase-8-8/review/f64-drift-experiment.txt`). Pinned for produced values by `serde_roundtrip.rs::json_f64_drift_is_at_most_one_ulp`, and those types are tested to that fixed point (`rt_wire!`). Fingerprints are computed in memory and never from parsed JSON, so integrity is unaffected. | **Owner decision:** enabling `float_roundtrip` changes a dependency's features. Recorded, not changed. |
| F88-2 | Medium (doc) | The `pipeline.rs` module doc said "the runtime enforces [authorization] before and after a job". No such runtime exists (D5): analysis, representation and comparator **library calls enforce no grant**. | **Fixed (doc):** the module doc now says this. Recorded as VR-03 in `voice.md` and `privacy.md`. A code fix (gating library calls) would be an API change, part of D5. |
| F88-3 | Low (doc) | `privacy.md`, `README.md` and `ARCHITECTURE.md` did not describe Phase 8: `privacy.md` said voice governance had "no implementation". The plan §18 sequence predated the 8.6 and 8.7 re-scopes. | **Fixed.** `ARCHITECTURE.md` now states that `ce-voice` is the one exception to "hosts depend on `communication-engine` only". |
| F88-4 | Low (measured) | Input quality flags clipping only at full scale, and estimates SNR only when the clip has pauses (E-03, E-04). | **Recorded** as VR-07. Changing the detectors would change the analyzer's output contract (version), so it needs an owner decision. |
| R-1 (8.7) | Low | Mutation M4 (revocation releasing the commit lock between the grant write and erasure) survives every test. | **Limitation, H-05.** A test that kills M4 must make another thread run inside that window. That needs a production hook, which the owner's F-2 guidance excludes; sleeps or loops are also excluded. The invariant is now documented on `revoke_grant`, and the production code holds the lock throughout (review §3). |
| R-3 (8.7) | Low | doc inaccuracies | **Fixed** (H-06): 8.7 report §2, §7 and §8; completion-status severities; `privacy.md`; plan §18. |
| R-2, R-4, R-5, R-6 (8.7) | Info | `Verified` is local to `refresh`; `SweepReport` has no integrity-blocked count; fingerprints hash `Debug`; integrity failures are audited as `ProfileUpdateRefused` | **Recorded, not changed.** R-4 and R-6 change public types (an API change, needing an owner decision). R-5 matters only for persistence, which is excluded. R-2 is a safe convention today. |

## 6. Risk register (§19, brought up to date: H-02)

| Risk (§19) | Status after 8.8 |
|---|---|
| DSP pitch unreliable on real speech | **open.** Synthetic accuracy is measured (E-01…E-05). Real speech is untested and stated as such (VR-06). |
| Statistical representation mistaken for identity | **mitigated, with residuals.** `kind = acoustic_statistics`; `UncalibratedMeasure`; no threshold. Residuals: 1:1 primitive VR-02, reconstruction VR-01 (owner-accepted). |
| Host misuse of grants (false consent) | **open by design.** CE enforces and the host attests. **Plus** library calls bypass grants entirely (VR-03, F88-2) until D5. |
| Scope creep into Phase 9 (playback) | **closed.** No creator or playback exists. |
| Touching Phase 7 orchestration | **closed for Phase 8.** Phase 7 code is untouched; the voice job service is D5. |
| Large public API surface | **reduced.** There is no facade API (D5). The `ce-voice` public surface is versioned contracts plus `eval`. |
| No real creation possible without models | **realized.** Creation contracts only; E-15 n/a. |
| *new:* Evaluation numbers over-read as real-world accuracy | mitigated: "synthetic" labelling throughout `phase-8-evaluation.md`; no biometric claims |
| *new:* Quality-flag blind spots (VR-07) | recorded; needs an owner decision to change analyzer output |
| *new:* JSON `f64` drift (F88-1) | recorded; needs an owner decision on a dependency feature |

## 7. Verification

* **Source state:** the G2 working tree on `53e3972`, committed as the
  8.8 implementation commit (`phase-8-progress.md`).
* **Toolchain:** rustc and cargo 1.97.0; cargo 1.85.0 for MSRV;
  cargo-deny 0.22.0.
* **Logs:** `docs/phases/evidence/phase-8-8/`.
* **Build state:** all workspace crates were cleaned (debug and release)
  before the recorded run. See the note at the end of this section.

| Check | Command | Result |
|---|---|---|
| Format | `cargo fmt --all -- --check` | exit 0 |
| Lint | `cargo clippy --workspace --all-targets --all-features -- -D warnings` | exit 0 |
| All gates | `scripts/verify.sh` (`verify.txt`) | **exit 0**, "all gates passed" |
| Tests, default features | (inside `verify.sh`) | **576 passed, 0 failed, 7 ignored**: 562 before 8.8, plus 10 evaluation and 4 serde tests |
| Tests, all features and doctests | (inside `verify.sh`) | **583 passed, 0 failed, 7 ignored** |
| Voice release gates | `cargo test --release -p ce-voice` (inside `verify.sh`) | **125 passed**: 111 before, plus 14 |
| Phase 3–7 release gates | (inside `verify.sh`) | 51 passed (11 + 2 + 1 + 2 + 35), unchanged |
| Examples | `voice_bench`, `lifecycle_bench`, `evaluate_voice` and the earlier phases' examples | exit 0 |
| Docs | `cargo doc`, warnings denied | exit 0 |
| Cross targets | `aarch64-apple-ios`, `aarch64-linux-android`, `x86_64-pc-windows-msvc`, `aarch64-apple-darwin`, `wasm32-unknown-unknown` | **compile-only**: pass |
| Supply chain | `cargo deny check` | advisories, bans, licenses and sources ok |
| MSRV | `cargo +1.85.0 test --workspace --all-targets` (`msrv-test-summary.txt`) | **exit 0; 576 passed, 0 failed, 7 ignored** |
| Repeated (T-12) | `cargo test --release -p ce-voice`, 5 times (`repeat-voice-release.txt`) | 5 of 5 exit 0, 125 passed each |
| Manifests | `git diff 53e3972 -- Cargo.toml Cargo.lock crates/*/Cargo.toml` | empty (no dependency change) |

* **Ignored (7):** the pre-existing Phase 7 audit reproductions `r1`…`r7`
  (unchanged; listed in `phase-8-7-review.md`).
* **Not run:**
  * the Talktual app and bridge gates (no Talktual or adapter change);
  * CI (no push without owner approval);
  * any real-speech evaluation (none is claimed).

**Incident.** The first `verify.sh` run failed two `ce-audio-intel` lib
tests. Cause: those test binaries had been built in the 8.7 reviewer's
worktree. That worktree shared this `CARGO_TARGET_DIR`, and cargo reused
the artifacts with the removed worktree's fixture path baked in.
* The failure was not in the code under test.
* Cleaning every workspace crate (35 GiB) and re-running gave the clean
  results above.
* Later reviewers use their own target directory.

## 8. Owner decisions needed (none blocks 8.8)

1. F88-1: enable `serde_json/float_roundtrip`, or accept 1-ulp drift.
2. R-4 and R-6: add an integrity-blocked count to `SweepReport` and a
   distinct audit kind (public API changes).
3. VR-07: improve the clipping and SNR detectors (an analyzer version
   change).
4. D5: approve a slot (a candidate is proposed in `phase-8-handoff.md`).

## 9. Independent review and follow-up

**Disposition:** the fresh-context review of `7f8f627`
(`phase-8-8-review.md`) is **ACCEPTED WITH LIMITATIONS**.
* No Critical, High or Medium finding.
* The reviewer's own runs: `verify.sh` exit 0, 576/583 passed, 7
  ignored; MSRV 576 passed.
* In the reviewer's mutation experiments, every relevant mutation made
  the pinned gate fail. The 8.7 mutation M4 still survives (R-1/H-05),
  and the reviewer judged the H-05 claim fair.

**Follow-up commit** (after the review; tests strengthened, documents
reworded; no production behaviour change):

| Finding | Action |
|---|---|
| V-1 Low | Added round trips for `AnalysisRequest`, `ConsistencyReport`, `ConsistencyVerdict`, `CreationResult`, `ArtifactRef`, `ExtensionValue`, `DescriptiveLabel`, `LabelSource` and `DescriptorFault` (`serde_roundtrip.rs`). T-02 wording corrected. |
| V-2 Low | F88-1 reworded: the 1-ulp bound and the fixed point hold for the produced values tested, not for arbitrary `f64` (up to 2 ulps measured). Test docs updated. |
| V-3 Low | `voice.md` §4: revocation's single critical section is marked as verified by review only (R-1, H-05). |
| V-4 Low | The E-09/E-12 scope is stated (sample rate only; other dimensions are in `compatibility.rs`). The test now asserts that both an equal-rate and a cross-rate cell exist. |
| V-5 Low | "tampered" renamed to "malformed" in `eval.rs` (field `malformed`), the snapshot, the test and the documents, with a D7 note: `validate` is structural. |
| V-6 Info | The stray "pure sine" case was removed from the `rejection` doc. |
| V-7 Info | Clipping wording now says the lowest tested case was 7.5 % and gives the detector threshold (`CLIPPING_RATIO` = 0.1 %). E-02 gives the measured errors (0.008–0.047 %). |
| V-8 Info | E-10 is labelled as whole-pipeline cost (an upper bound on representation cost). |
| V-9 Info | The ledger row has the SHAs. |
| V-10 Info | T-07 now notes that cooperative timeout is covered in `analysis.rs`. |

**Re-verification after the follow-up:**
* `cargo fmt --check`: 0.
* Workspace clippy `-D warnings`: 0.
* `scripts/verify.sh`: **exit 0**. Tests 576/0/7 (default) and 583/0/7
  (all features), voice release 125, `cargo deny` ok
  (`evidence/phase-8-8/verify-after-review.txt`).
* `cargo +1.85.0 test -p ce-voice --all-targets`: exit 0, 125 passed
  (`msrv-ce-voice-after-review.txt`).
* The test counts are unchanged because the new checks were added to
  existing tests.
* The follow-up was not re-reviewed separately. It is in the scope of the
  8.9 independent audit.
