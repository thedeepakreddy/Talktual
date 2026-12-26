# Phase 8.8 independent review: hardening, evaluation and documentation

> **Repository copy.** Committed verbatim from the reviewer's output. The
> reviewer's scratch paths (`…/scratchpad/…`) are not durable. The
> evidence summaries, the mutation script and the f64 drift experiment
> are copied to `docs/phases/evidence/phase-8-8/review/`. Full logs were
> not committed.

* **Reviewer:** independent reviewer context (Claude; separate context from the implementer; did not write this code).
* **Date:** 2026-12-17.
* **Reviewed SHA:** `7f8f627766fb5b917924c42c8a9e18b65c0a07f9` (detached worktree), change set `git diff 53e3972..7f8f627` (commits `08296d0` implementation + docs, `7f8f627` evidence logs renamed `.log` → `.txt`). Baseline `53e3972` = Phase 8.7 accepted with limitations.
* **Scope:** traceability gate G2 (E-01…E-19, T-01…T-12, H-01…H-06, DOC-01, DOC-02), judged against `phase-8-plan.md` §5, §12, §14, §15, §18, §19, §21, `phase-8-traceability.md` and `phase-8-7-review.md` (R-1…R-7). No requirements were invented.
* **Build isolation:** every cargo command ran with `CARGO_TARGET_DIR=<worktree>/target-review CARGO_INCREMENTAL=0`; the directory was deleted at the end. `/home/user/Talktual` was not touched. No git state was changed; the worktree is clean (`git status --short` empty).

## 1. Method and what I read

1. Read plan §5, §11–§21, the full traceability matrix, the 8.7 review findings table and R-1 details, the 8.8 report, `phase-8-evaluation.md`, `docs/architecture/voice.md`, and the diffs of `privacy.md`, `README.md`, `ARCHITECTURE.md`, `pipeline.rs`, `lifecycle/mod.rs`, `lib.rs`, `phase-8-7-report.md`, `phase-8-7-review.md`, `phase-8-completion-status.md`, `phase-8-plan.md`, `phase-8-progress.md`, `phase-8-checkpoint.md`, `scripts/verify.sh`.
2. Read all of `crates/ce-voice/src/eval.rs` (1 328 lines), `tests/evaluation.rs`, `tests/serde_roundtrip.rs`, `examples/evaluate_voice.rs` and `tests/data/evaluation.snapshot.md`.
3. Checked code claims against source: `SERVED_SCOPES` (`lifecycle/policy.rs:57-64`), policy evaluation order (`policy.rs:102-134`), `revoke_grant` (`lifecycle/mod.rs:546-579`), `LifecycleLimits::default` (`mod.rs:121-133`), `issue_grant` consent check (`mod.rs:473-478`), `STATS_MIN_RATE`/`STATS_DIMS`/bands (`representation.rs:51-59`), the characteristic registry (`ce-core/src/voice/characteristic.rs:72`, 11 ids), quality thresholds (`quality.rs:19-31`), `VoiceRepresentation::validate` (`ce-core/src/voice/representation.rs:305-333`), `ce-voice/Cargo.toml`.
4. Enumerated every public `Serialize` type in `ce-core::voice` (99 derives; `ce-voice` has none) and searched every voice test suite for a JSON deserialization of each.
5. Re-ran the gates (§3), compared the example output, the snapshot and the evaluation doc byte for byte, and ran 7 mutation experiments plus a temporary serde probe (§4), each reverted with `git checkout -- .`.
6. Ran a stand-alone experiment (scratch crate, `serde_json =1.0.157`, the locked version, built offline) on 10 M + 20 M `f64` values to test the general statements in finding F88-1.

## 2. Requirement-by-requirement verdicts

| ID | Claim | Verdict | Evidence |
|---|---|---|---|
| E-01 | pitch error over 80–400 Hz × 8/16/48 kHz | **verified** | `eval::pitch_grid` (6 f0 × 3 rates, 3 s); snapshot max error 0.097 % (400 Hz @ 8 kHz); property `< 0.5 %` and `LowSampleRate` at 8 kHz asserted |
| E-02 | jitter and level | **verified** | `eval::jitter_and_level` (jitter 0–4 %, peak 0.01–0.9); errors 0.008–0.047 %. Report §3 wording "unaffected by jitter" is slightly strong (Info V-7); evaluation doc wording is accurate |
| E-03 | noise at set SNRs, monotone degradation | **verified** | `eval::noise_sweep` (steady + paused, 7 SNRs). Snapshot series are strictly monotone (steady 0.005→0.984 %, paused 0.010→0.563 %); the 0.01 pp tolerance is not exercised by current data. Property asserts monotone, ×10 overall, rejection at 0 dB, falling SNR estimate, `Noisy` 5–15 dB. Mutation MUT2 killed it |
| E-04 | clipping | **verified** | `eval::clipping`; full-scale saturation flagged, below-full-scale limiting not detected (asserted as limitation). Doc phrase "from 7.5 % upward" describes the lowest tested case, not the detector threshold (`CLIPPING_RATIO` = 0.1 %) (Info V-7) |
| E-05 | voiced-ratio accuracy | **verified** | `eval::voiced_share`, ground truth from 500 ms spans; max abs error 0.011; property ≤ 0.05 |
| E-06 | rejection of silence / noise-only | **verified** | silence, white, pink, 150 ms burst all `Unusable`, rejected, no pitch. Stale doc comment mentions a "pure sine" case that does not exist (`eval.rs:406`, Info V-6) |
| E-07 | determinism | **verified** | 3 in-process analyses bit-identical with equal fingerprints; my 3 release test runs and 2 example runs produced byte-identical tables |
| E-08 | dimension and version validation | **verified, with wording issue** | 7 malformed copies rejected by `validate`. They are *malformed*, not *tampered*: a well-formed altered vector passes `validate` (structural check only). Wording could be read as tamper detection (Low V-5) |
| E-09 | compatibility matrix | **partially verified** | the evaluation matrix is 2×2 over sample rates (16/48 kHz); only `SampleRateMismatch` is exercised. Kind/implementation/version/dims/normalization/layout refusals exist in `compatibility.rs` (13 tests) but are not part of the evaluation or cited by it (Low V-4) |
| E-10 | cost per second of audio, not pinned | **verified** | example prints it; my run: 2.58 / 5.69 / 27.03 ms per audio s at 8/16/48 kHz vs doc 2.54 / 5.53 / 25.65 (same order). Measures the whole pipeline, not representation alone (Info V-8) |
| E-11 | same- vs different-generator separation, synthetic only | **verified** | min within 0.9972 > max between 0.9432; property asserted; doc explicitly says it says nothing about separating people |
| E-12 | incompatible pairs rejected | **partially verified** | as E-09: rate mismatch only in the evaluation; the property would pass vacuously if 48 kHz extraction failed (snapshot still guards) (Low V-4) |
| E-13 | calibration stated as absent | **verified** | `all_uncalibrated` asserted over 120 scores; mutation MUT7 (`calibrated: true`) killed 3 tests |
| E-14 | enrollment lifecycle and policy behaviour | **verified** | 11 scenarios on fresh in-memory lifecycles; expected outcome hard-coded, observed computed; mutation MUT4 (drop session-consent check) killed the scenario test and the snapshot |
| E-15 | creation n/a | **verified (n/a correct)** | no creator exists in `ce-voice`; plan §18 "as executed" note and risk register record it |
| E-16 | synthetic only, generated in code | **verified** | eval/example/tests use only `ce_voice::synth` / `ce_audio_intel::synth`; no `std::fs`, `include_bytes`, network or model; the only file input is the snapshot via `include_str!` in the test |
| E-17 | results in `phase-8-evaluation.md`, labelled synthetic | **verified** | doc tables equal the snapshot (one trailing blank line differs); synthetic labelling at top, per section and in limitations |
| E-18 | pinned gate in `verify.sh` | **verified** | `tests/evaluation.rs` runs inside `cargo test --release -p ce-voice` in `verify.sh`; snapshot equality is genuine (line diff, then a panic even if only line count or trailing text differ); mutations MUT1–MUT4, MUT7 all failed the gate |
| E-19 | `eval` module | **verified** | `crates/ce-voice/src/eval.rs`, `pub mod eval` in `lib.rs` (the only public addition) |
| T-01 | Unit audit | **verified** | cited files and counts exist (analysis 20, lifecycle_policy 8, voice_contracts 18, voice_lifecycle_contracts 6) |
| T-02 | serde round trips for every voice type; gap filled | **partially verified** | `serde_roundtrip.rs` (4 tests) adds real produced values and 6 contract types. Still no JSON deserialization anywhere of `AnalysisRequest`, `ConsistencyReport`, `ConsistencyVerdict`, `CreationResult`, `ArtifactRef`, `ExtensionValue`, `DescriptiveLabel`/`LabelSource` (and `DescriptorFault` is serialize-only). A temporary probe showed they all round-trip, so this is an evidence gap, not a defect. Report claim "plus every contract-only type" is inaccurate (Low V-1) |
| T-03 | Integration | **verified as D5** | no facade, runtime or `EventPayload` voice variant; `communication-engine` crate unchanged |
| T-04 | Lifecycle | **verified** (lifecycle part) / D5 | cited suites and counts exist (enrollment 10, profiles 9, erasure 11) |
| T-05 | Concurrency | **verified** (lifecycle part) / D5 | `lifecycle_compare.rs` 17 tests incl. `f2_*`; `ending_a_session_…` checks the other session's profile survives. R-1 limitation stated |
| T-06 | Cancellation | **verified** (enrollment/pipeline) / D5 | cited tests exist |
| T-07 | Fault injection | **verified** / D5 | `FaultyProfiles`, `FaultyGrants`, cited tests exist. Audit slightly *under*-states coverage: `analysis.rs::failures_timeouts_cancellation_and_invalid_output_never_become_success` covers adapter timeout via deadline (Info V-10) |
| T-08 | Privacy | **verified** | cited tests exist (`audit_records_are_operational_…`, `characteristic_ids_are_namespaced_…`, erasure and policy suites) |
| T-09 | Resource | **verified** / D5 | cited tests exist |
| T-10 | Regression | **verified** | my `verify.sh` exit 0; MSRV 576/0/7 (§3) |
| T-11 | Cross-platform (compile-only) | **verified** | 5 targets compiled in my `verify.sh` run (toolchain file installs them) |
| T-12 | Repeated | **verified** (implementer's ×5 evidence file present); I ran the evaluation gate ×3 and the full `ce-voice` release suite ×3 (under M4) |
| H-01 | §12 threat model checked against code | **verified, with one overstated evidence cell** | every row checked (see §6); "create is not a served scope" true (`SERVED_SCOPES` = enroll, read_profile, extract_representation, modify_profile, delete, compare); VR-03 true (`eval::analyze` itself runs the pipeline with an un-issued grant id). The "profile reuse after revocation" row cites `f2_revocation_…` as evidence for "under the commit lock", which no test detects (M4 survives) and the residual cell omits R-1/H-05 (Low V-3) |
| H-02 | risk register updated | **verified** | report §6 covers every §19 row plus 3 new risks |
| H-03 | audit defects fixed or recorded | **verified** | F88-2/F88-3 doc fixes present; F88-1, F88-4, R-4, R-6 recorded for owner decision; no code change beyond docs + `eval` |
| H-04 | owner decisions preserved | **verified** | see §6 |
| H-05 | M4 not testable without a production hook | **verified (fair claim)** | I re-applied M4: 3/3 full `ce-voice` release runs green (125/125). The window between `drop(st)` and re-lock contains no injected call (grant and profile stores, clock, consent and ids are all invoked under the lock), and `std::sync::Mutex` gives no ordering guarantee, so a competitor can only enter the window by scheduling luck. A deterministic kill needs a seam inside the window (excluded) or a model checker (new dependency, excluded). R-1's *optional* accounting assertion was not added; acceptable as optional |
| H-06 | 8.7 R-3 doc inaccuracies | **verified** | 8.7 report §2/§7/§8 relabelled (§7 table still lists removed tests, but now says so and points to §11); severities corrected; `privacy.md` updated; ledger forward references annotated; plan §18 "as executed" note |
| DOC-01 | `voice.md` describes actual behaviour | **verified** | spot-checked: crate deps, served scopes, limits table, registry size 11, `ce.voice.stats` 32 dims / 24 bands 100–7600 Hz / 16 kHz minimum, unenforced job fields, D7 wording. Minor: profile-state paragraph omits explicit `suspend_profile` as a suspension cause (it is in the operations table) |
| DOC-02 | report and ledger | **verified** | `phase-8-8-report.md`, ledger section present; ledger 8.8 row has commit "—" (Info V-9) |

## 3. Verification results

Toolchain: rustc/cargo 1.97.0 (from `rust-toolchain.toml`), cargo 1.85.0 for MSRV. Host: Linux x86_64, 4 logical CPUs.

| Command (from `communication-engine/`) | Exit | Counts | Notes |
|---|---|---|---|
| `bash scripts/verify.sh` | **0** ("all gates passed") | see rows below | 700 s wall clock. Executed: fmt, clippy `-D warnings`, tests, doc `-D warnings`, smoke examples, release gates, `cargo deny` (advisories, bans, licenses, sources ok) |
| ↳ `cargo test --workspace --all-targets` | 0 | **576 passed, 0 failed, 7 ignored** (71 test binaries) | matches the claim; 7 ignored = Phase 7 `r1`…`r7` audit reproductions |
| ↳ `cargo test --workspace --all-features` | 0 | **583 passed, 0 failed, 7 ignored** (68 binaries, incl. doctests) | matches |
| ↳ `cargo test --release -p ce-voice` | 0 | **125 passed**, 0 failed (14 binaries) | matches (111 + 10 evaluation + 4 serde) |
| ↳ Phase 3–7 release gates | 0 | 11 + 2 + 1 + 2 + 35 = 51 passed | matches |
| ↳ cross-target `cargo check` | 0 | — | **compile-only**: aarch64-apple-ios, aarch64-linux-android, x86_64-pc-windows-msvc, aarch64-apple-darwin, wasm32-unknown-unknown |
| `cargo +1.85.0 test --workspace --all-targets` | **0** | **576 passed, 0 failed, 7 ignored** (71 binaries) | 221 s; matches |
| `cargo test --release -p ce-voice --test evaluation` ×3 | 0, 0, 0 | 10 passed each | 8.33 s / 8.52 s / 8.37 s |
| `cargo run --release -p ce-voice --example evaluate_voice` ×2 | 0, 0 | — | output before `## E-10` equals the snapshot except one trailing blank line; the two runs are byte-identical |
| doc vs snapshot | — | — | `phase-8-evaluation.md` tables equal the snapshot (one trailing blank line) |
| `git diff 53e3972 7f8f627 -- Cargo.toml Cargo.lock crates/*/Cargo.toml` | 0 | empty (0 bytes) | no dependency change; `crates/communication-engine` and `crates/ce-core` have no changes at all |

**Executed vs compile-only vs ignored:** all tests above executed except the 7 ignored Phase 7 reproductions; the 5 cross targets are compile-only; wasm is not executed.

**Not run:** CI (no push); Talktual app/bridge gates (no Talktual change); real hardware; any real-speech evaluation (none claimed); the implementer's ×5 repetition of the full voice release suite (I ran the evaluation gate ×3 and the full suite ×3 under mutation M4 only). Snapshot behaviour on non-x86_64 platforms is untested (documented by the implementer).

Evidence files in this directory: `verify-summary.txt`, `verify-exit.txt`, `verify-full.log`, `msrv-summary.txt`, `msrv-exit.txt`, `msrv-full.log`, `eval-repeat.txt`, `evaluate_voice.run1.out`, `evaluate_voice.run2.out`, `doc-snapshot-example-compare.txt`, `mutations.txt`, `manifest-and-scope-check.txt`, `f64-drift-experiment.txt`, `f64-drift-experiment.rs`.

## 4. Mutation experiments

All applied with `mutate88.py` (scratchpad), run, then reverted with `git checkout -- .`; full output in `mutations.txt`.

| ID | Mutation | Command | Result |
|---|---|---|---|
| MUT1 | `STATS_BAND_HI_HZ` 7600 → 7500 (representation DSP constant) | `--test evaluation` | **killed**: snapshot differs at line 132 (similarity table); properties pass (expected: separation still holds) |
| MUT2 | `NOISY_SNR_DB` 15 → 12 | `--test evaluation` | **killed**: snapshot (line 55) and `degradation_with_noise_…` (`Noisy` property) |
| MUT3 | snapshot digit 0.9972 → 0.9971 | `--test evaluation` | **killed**: snapshot line 139 |
| MUT4 | policy: session-consent check removed | `--test evaluation` | **killed**: `every_lifecycle_scenario_matches_its_contract` and snapshot (line 149) |
| MUT5 | `rt_wire!(&a.analysis)` → exact `rt!` | `--test serde_roundtrip` | **fails**: confirms the `f64` drift of F88-1 really occurs on produced values |
| MUT7 | comparator emits `calibrated: true` | `--test evaluation` | **killed**: 3 tests (validation error and uncalibrated property) |
| MUT6 | 8.7 M4: `drop(st); let mut st = self.lock()?;` between grant `put` and erasure | `cargo test --release -p ce-voice --tests` ×3 | **survived** 3/3 (125 passed each) — consistent with H-05/R-1 |
| probe | temporary test round-tripping `AnalysisRequest`, `ConsistencyReport`, all `ConsistencyVerdict`s, `CreationResult`/`ArtifactRef`, all `ExtensionValue` kinds, `DescriptiveLabel`, `DescriptorFault` | `cargo test -p ce-core --test voice_contracts review88` | passed: the serde gap (V-1) hides no defect |

**F88-1 stand-alone experiment** (`f64-drift-experiment.txt`): with `serde_json` 1.0.157 default features, uniformly drawn values in [0, 500), [−100, 0) and [0, 1) (2.5 M each) drifted by at most 1 ulp and were always a fixed point after one round trip. Random finite bit patterns (2.5 M) drifted by up to **2 ulps**, and 246 208 of the drifted values drifted **again** on the second trip (example: 1.263462896392155e-11 → …549e-11 → …548e-11). So the report's general statements ("up to 1 ulp", "reaches a fixed point after one round trip") hold for measurement-range values, not in general (Low V-2).

## 5. Findings

| ID | Severity | Location | Issue | Impact | Recommendation |
|---|---|---|---|---|---|
| V-1 | Low | `docs/phases/phase-8-8-report.md:69`; `phase-8-traceability.md:71` (T-02); `tests/serde_roundtrip.rs:1-6` | T-02 claims the serde gap is filled and the report says `serde_roundtrip.rs` covers "every contract-only type". No suite deserializes `AnalysisRequest`, `ConsistencyReport`, `ConsistencyVerdict`, `CreationResult`, `ArtifactRef`, `ExtensionValue`, `DescriptiveLabel`/`LabelSource`; `DescriptorFault` is serialize-only. | Evidence gap only: my probe shows they round-trip. §14 "every type" is not fully evidenced. | Add these round trips to `serde_roundtrip.rs` (test-only change), or reword T-02 to "gap partly filled" and list the remaining types. |
| V-2 | Low | `phase-8-8-report.md:85` (F88-1); `tests/serde_roundtrip.rs:34-40, 151-156` | F88-1 states drift is "up to 1 ulp" and that a value "reaches a fixed point after one round trip" as general facts. With the locked `serde_json`, arbitrary `f64`s drift up to 2 ulps and ~33 % of drifted ones drift again. True for the measurement ranges tested. | The finding understates the drift for out-of-range values; a host relying on the stated bound could be wrong. The tests themselves are correct for the produced values. | Reword: "observed ≤ 1 ulp and idempotent for measurement-range values; up to 2 ulps and not idempotent in general". The owner decision on `float_roundtrip` stands. |
| V-3 | Low | `docs/architecture/voice.md:165` (§4 threat row "Profile reuse after revocation") | Mitigation "under the commit lock; linearized with comparison" cites `f2_revocation_…` as evidence, but the single-critical-section property is untested (M4 survives, R-1/H-05); the residual cell does not mention this. | Overstates test evidence for one mitigation in the H-01 deliverable. Production code is correct by inspection. | Add "lock scope verified by review only (R-1, H-05)" to the evidence or residual cell. |
| V-4 | Low | `src/eval.rs:506-548` (`compatibility`); `phase-8-evaluation.md:146-160, 248-249`; `tests/evaluation.rs:149-163` | The E-09/E-12 "compatibility matrix" exercises one incompatibility dimension (sample rate). The other reasons are covered by `compatibility.rs`, but the evaluation neither tests nor cites them. The property passes vacuously if 48 kHz extraction fails (only the snapshot would catch it). | E-09/E-12 are narrower than the "compatibility matrix" heading suggests. | State the scope in the doc and cite `compatibility.rs`; assert that at least one cross-rate cell exists. |
| V-5 | Low | `phase-8-8-report.md:56`; `phase-8-evaluation.md:37, 136, 244`; `eval.rs:437` | E-08 calls the 7 cases "tampered copies". They are malformed copies; `VoiceRepresentation::validate` is structural, and a well-formed altered vector passes it. | Can be misread as tamper detection, against the D7 position that nothing here is tamper-proof. | Rename to "malformed copies" and add one sentence that `validate` does not detect well-formed alteration (D7, VR-04). |
| V-6 | Info | `src/eval.rs:404-407` | E-06 doc comment lists "a pure sine (no harmonics)", which is not among the cases. | Stale comment. | Remove or add the case. |
| V-7 | Info | `phase-8-evaluation.md:233`; `phase-8-8-report.md:51` | "Clipping flagged from 7.5 % upward" is the lowest tested case (the detector threshold is `CLIPPING_RATIO` = 0.1 %); "unaffected by jitter" for errors 0.008–0.047 %. | Wording only. | Reword. |
| V-8 | Info | `phase-8-traceability.md` E-10; `phase-8-evaluation.md:199` | Cost is measured for the whole pipeline (analysis + representation), while §15 lists it under Representation. | Label precision. | Say "pipeline cost". |
| V-9 | Info | `phase-8-progress.md:32` | Ledger 8.8 row has commit "—" although `08296d0` and `7f8f627` exist. | Ledger lags. | Fill in at the next ledger update. |
| V-10 | Info | `phase-8-8-report.md` §4 T-07 | Says adapter timeout is D5, but `analysis.rs::failures_timeouts_cancellation_and_invalid_output_never_become_success` covers cooperative adapter timeout. | Under-claim, not over-claim. | Optional rewording. |

No Critical, High or Medium findings. No false statement found in README, ARCHITECTURE, `privacy.md`, the `pipeline.rs` module doc or the `revoke_grant` doc. The F88-2/F88-3 fixes and the 8.7 R-1/R-3 dispositions are honest. R-2, R-4, R-5 and R-6 are correctly recorded as not changed (API change or persistence-only).

## 6. Owner-constraint check

| Constraint | Preserved | Evidence |
|---|---|---|
| Same-subject comparison requires `compare` + `extract_representation` | yes | no lifecycle logic changed (diff of `lifecycle/` is the `revoke_grant` doc comment only); `lifecycle_compare` passes |
| Budgets, rate limits, rounding deferred | yes | no code added outside `eval.rs`; none in eval |
| D7: FNV is not tamper-proof | yes, with wording caveat | `voice.md` §3 and VR-04 say so; V-5 asks for "malformed" wording |
| Persistence, profile-to-profile, cross-subject comparison excluded | yes | no such code; E-14 cross-subject scenario is denied |
| No dependency change | yes | manifest diff empty (0 bytes) |
| No material API/security/runtime/persistence/consent/data-flow change; only `ce_voice::eval` added | yes | source diff: `lib.rs` `pub mod eval`, `eval.rs` new, doc comments in `pipeline.rs` and `lifecycle/mod.rs`; `ce-core` and `communication-engine` crates unchanged |
| D5 not implemented | yes | no facade, runtime, job or `EventPayload` change |
| Evaluation synthetic only, labelled, no biometric/identity/real-speech claims | yes | no I/O or models; labelling in module doc, example, test, report and evaluation doc; separation explicitly "says nothing about separating people" |
| No invented requirements | yes | H-05/H-06 trace to 8.7 R-1/R-3; H-rows marked *interpretation* map §18 |

## 7. Limitations of this review

* Single host (x86_64 Linux); snapshot stability on other platforms not tested.
* The full `ce-voice` release suite was repeated 3 times only with M4 applied; the unmutated suite ran once in release (inside `verify.sh`) plus the evaluation gate 3 times.
* Serde coverage was established by source search plus a probe of the types I found missing; a type nested only inside a large value could have been mis-attributed as covered.
* I did not re-review 8.1–8.7 code beyond what 8.8 cites; the §14 audit was checked for existence and relevance of cited tests, not for the full adequacy of each.
* Owner approvals referenced by the implementer (8.6/8.7 re-scopes, D-decisions) were taken from the repository documents, not independently confirmed.
* Mutation coverage is the 7 mutations listed; it is not exhaustive.

## 8. Disposition

**ACCEPTED WITH LIMITATIONS.**

Every G2 row I could check is supported by code, tests and reproducible output. The pinned evaluation gate is real and deterministic: byte-exact snapshot equality plus non-tautological properties, killed by 5 of 5 relevant mutations. `verify.sh`, the all-features run, MSRV and the manifests reproduce the claimed numbers exactly (576/0/7, 583/0/7, 125, MSRV 576/0/7). No owner constraint is violated.

There are no Medium or higher findings. The limitations are:
* five Low documentation and evidence-precision findings (V-1 to V-5), none of which changes behaviour or hides a defect (the V-1 probe passed);
* the accepted R-1/H-05 limitation that the revocation lock scope is protected by review only (M4 re-confirmed surviving);
* synthetic-only evidence, with a platform-tied snapshot;
* the D5-dependent parts of §14.

V-1 to V-5 should be corrected in the next docs pass (8.9 is the natural place).
