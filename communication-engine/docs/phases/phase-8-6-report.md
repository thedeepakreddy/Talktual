# Phase 8.6 report: voice representation comparison semantics and evaluation foundation

* **Branch:** `claude/youthful-cannon-l2se16` (local only).
* **Baseline:** `b21a58c` (Phase 8.5), clean tree, `origin/main` at
  `12456ab`. Ancestors: `5b7d89c`, `407219b`, `7399ab4`, `34ab35c`,
  `c5320eb`.
* **Status:** gap closure implemented and verified locally; awaiting
  review (§7).

## 1. How this phase ran

1. **Reconnaissance (no changes).** It found that the requested pairwise
   comparison **already existed**, so no new operation was built (§2).
   Three gaps were reported:
   * the score semantics label;
   * missing numerical tests;
   * no consolidated contract document.
2. **The owner chose Option A** and the voice-specific semantics type.
   Gap closure was authorized; a new comparator or comparison API was not.

## 2. Existing functionality found (not changed)

| Requirement | Already provided by | Since |
|---|---|---|
| Pairwise operation on two caller-supplied representations | `Comparator::compare(a, b, max_dims)`; `CosineComparator`, `ScriptedComparator` | 8.2 / 8.3 |
| Metric and version identity | `method: "cosine"`, provenance `ce.voice.cosine` 1.0.0 | 8.2 |
| Metadata-first compatibility, exact rate and layout, recognized extractor list | `decide_comparison` in both comparators | 8.5 |
| Typed refusals and errors | `Refused { Incompatible { reasons } }`; `DescriptorFault`; codes | 8.1 / 8.5 |
| Uncalibrated, not identity; no thresholds or search | `calibrated: false`, mandatory limitations, no 1:N target | 8.1 / 8.2 |
| f64 accumulation; `None` for empty, mismatched, zero-norm or non-finite input | `cosine()` | 8.2 |
| NaN, +∞ (raw helper), tiny and huge magnitudes, bounds tests | `analysis.rs::cosine_is_numerically_stable` | 8.2 |
| Bounded work, no logging | O(dims ≤ `max_dims`); comparators emit nothing | 8.2 |
| Synthetic, seeded evaluation | `voice_bench` similarity matrix; analysis and compatibility tests | 8.2 / 8.5 |

## 3. Gap closure (changed in 8.6)

### 3.1 Semantics correction (decision D-8.6-1)

* **Defect.** `SimilarityScore.semantics` was typed `ScoreSemantics`, the
  detector-score enum shared with voice activity, speech, semantics and
  translation. It was set to `HeuristicConfidence`, documented as "a
  monotonic confidence in [0, 1]". Cosine has range [−1, 1] and is not a
  confidence.
* **Change.**
  * A voice-specific `ce_core::voice::SimilaritySemantics` with a single
    variant, `UncalibratedMeasure` (`"uncalibrated_measure"`).
  * `SimilarityScore.semantics` now has this type.
  * `SimilarityScore::validate` requires it, together with `calibrated:
    false`.
  * Both comparators set it.
* **Why this approach (smallest sound change).** Only four constructions
  of `SimilarityScore` exist: cosine, scripted and two 8.1 test fixtures.
  * The shared `ScoreSemantics` enum is untouched. It is exhaustive and
    matched across five crates.
  * The representation-quality `Confidence` (which uses `ScoreSemantics`)
    is untouched. It is a separate quality field, not the comparison
    output.
* **API impact.**
  * Source: code that builds a `SimilarityScore` must use the new type.
  * Wire format: `"semantics":"heuristic_confidence"` becomes
    `"uncalibrated_measure"`, and the old labels no longer deserialize.
    Comparison outcomes are never persisted, so no stored data is
    affected.
  * No other crate uses `SimilarityScore`: checked with `grep` over
    `crates/` and `adapters/`.
* **Behaviour preserved.** Metric, values, refusal rules, limitations and
  the comparator API are all unchanged (§6).
* **Consumers cannot read calibration from the semantics field**: no
  variant can express calibration, probability or confidence.

### 3.2 Numerical and adversarial tests

These run at the public comparator boundary. File:
`crates/ce-voice/tests/comparison_contract.rs`, 6 tests.

| Test | Shows |
|---|---|
| `scores_are_labelled_uncalibrated_measures_never_confidence` | both comparators output `uncalibrated_measure` with `calibrated: false`; metric and version identity; no "confidence" or "probability" in the JSON; old labels refused on deserialization; `calibrated: true` invalid |
| `infinities_are_errors_for_compatible_pairs_and_unread_for_refused_ones` | +∞, −∞ and NaN through the comparator (both argument orders) give `voice.representation_invalid`; in a rate-mismatched pair the same values give `Refused`, so they were never read |
| `extreme_finite_values_are_rejected_not_overflowed_or_rescaled` | `f32::MAX`-scale vectors (all, one, and negative) are refused as non-unit, never rescaled or clamped; the raw cosine of `f32::MAX` vectors is finite (f64, no overflow) |
| `subnormal_and_degenerate_vectors_behave_as_specified` | a unit vector with a subnormal component compares normally; an all-subnormal vector (≈ zero norm) is invalid; the raw cosine of subnormal vectors is finite (≈ 1); a zero vector is invalid with no value fabricated; a value count ≠ dims is invalid |
| `cosine_invariants_hold_on_seeded_synthetic_vectors` | self gives 1, the opposite vector gives −1; 16×16 seeded unit vectors (`Rng`, seed 86) stay in [−1, 1], symmetric bit for bit, deterministic on repeat, with valid outcomes |
| `comparison_is_bounded_by_the_dimension_limit` | a descriptor over `max_dims` is refused before any value (`invalid_dimensions`) |

The base representation is extracted by the real pipeline from
`ce_voice::synth` (default settings, 16 kHz mono, 4 s). Other vectors are
seeded values under the same recognized metadata.

### 3.3 Contract documentation

`docs/architecture/voice-comparison.md` covers:
* purpose and non-goals;
* the input model and implementations;
* the decision and validation order;
* the Phase 8.5 restrictions;
* the metric and its numerical behaviour;
* the output and semantics, errors and refusals;
* privacy, evaluation boundaries and limitations.

It describes only what is implemented. It marks the `voice.unsupported`
path as defensive and unreachable for recognized inputs.

### 3.4 Other changed files

* `crates/ce-core/tests/voice_contracts.rs`: the two 8.1 fixtures were
  updated to the new type.
  * The "calibrated is invalid" case previously used
    `CalibratedProbability` with `calibrated: true`. That label can no
    longer be expressed, so the case now uses `UncalibratedMeasure` with
    `calibrated: true`, and **the assertion is unchanged (invalid)**.
* `scripts/verify.sh`: the voice step label now reads 8.2–8.6. The
  commands are unchanged.

## 4. Scope confirmation

* **Not added:**
  * a comparator, comparison API or second cosine;
  * identification, search, discovery, ranking, matching or one-to-many
    comparison;
  * verification, authentication, thresholds, calibration or confidence
    claims;
  * lifecycle or profile integration;
  * conversions or resampling;
  * real audio or datasets, downloads, dependencies or Talktual work.
* **Unchanged:** Phase 8.4 policy, consent, enrollment, revocation and
  erasure, and Phase 8.5 compatibility rules.
* **Phase 8.7 not started.**

## 5. Privacy, diagnostics, resources and cancellation

* No events and no logging in the comparison path.
* Errors carry codes, fault names and reason names only.
* Work is O(dims) with dims ≤ `max_dims` (≤ 65 536). It takes no
  cancellation input because the work is bounded and pure, as documented.
  No runtime service exists.

## 6. Evidence that behaviour is preserved

* Every pre-existing comparator test passes unchanged, including the 8.2
  analysis, 8.3 integrity and 8.5 compatibility suites (§7).
* The `voice_bench` similarity matrix, which pins scores, is part of the
  verify run.

## 7. Verification (2026-11-25)

| Gate | Command | Result |
|---|---|---|
| Full gate | `scripts/verify.sh` | exit 0, "all gates passed" (12 min 16 s). The first attempt stopped at the format check (the new test file was unformatted). After `cargo fmt` it was re-run in full. |
| Format, clippy (all targets and features, `-D warnings`), rustdoc (`-D warnings`), smoke examples, Phase 3–7 gates | verify | ok |
| Tests, default features | verify | **545 passed, 0 failed, 7 ignored** (8.5: 539 + 6 new) |
| Tests, all features | verify | **552 passed, 0 failed, 7 ignored** |
| Ignored | — | the 7 pre-existing Phase 7 audit reproductions (unchanged) |
| Voice step | release `ce-voice` tests, `voice_bench`, `lifecycle_bench` | 94 passed; benchmarks ran |
| MSRV | `cargo +1.85.0 test --workspace --all-targets` | **545 passed, 0 failed, 7 ignored** |
| MSRV, all features | `cargo +1.85.0 check --workspace --all-targets --all-features` | ok |
| Cross targets | verify | iOS, Android, Windows MSVC, macOS and wasm32: 5 `cargo check` runs, **compile only**, none skipped; no runtime testing on them |
| Licences and advisories | `cargo deny` | advisories, bans, licenses and sources all ok |
| Repeated runs | `comparison_contract`, `compatibility`, `analysis` in release ×10 | 10/10 clean, 39 tests each |
| Dependencies | `Cargo.lock` | unchanged; no dependency added |
| Not run | Talktual gates | no Talktual or bridge code changed |

## 8. Traceability

| ID | Requirement | Where | Evidence | Status |
|---|---|---|---|---|
| R-1 | Two caller-supplied representations only (no ids, stores, search) | existing `Comparator::compare` | §2; contract doc §2 | verified (existing) |
| R-2 | Metric and version identity | existing method and provenance | `scores_are_labelled…` | verified |
| R-3 | Uncalibrated measurement, not confidence | **`SimilaritySemantics`** (8.6) | `scores_are_labelled…`, `voice_contracts` | verified |
| R-4 | Typed refusals and errors | existing | contract doc §7; tests §3.2 | verified |
| R-5 | Phase 8.5 compatibility reused, metadata first | existing `decide_comparison` | `infinities_…`, 8.5 suites | verified |
| R-6 | Non-finite inputs (NaN, ±∞) at the boundary | tests (8.6) | `infinities_…` | verified |
| R-7 | Extreme finite and overflow | tests (8.6) | `extreme_finite_…` | verified |
| R-8 | Subnormal and underflow, degenerate and zero norm, shape | tests (8.6) | `subnormal_and_degenerate_…` | verified |
| R-9 | Deterministic synthetic evaluation with provenance | tests (8.6), seed 86 | `cosine_invariants_…` | verified |
| R-10 | Bounded work | existing `max_dims` check | `comparison_is_bounded_…` | verified |
| R-11 | Cancellation and deadline where supported | not applicable (bounded pure work) | §5 | documented |
| R-12 | Privacy-safe diagnostics | existing (no logging) | contract doc §8 | verified |
| R-13 | Consolidated contract documentation | `voice-comparison.md` | — | done |
| R-14 | Report, traceability, ledger | this file, `phase-8-progress.md` | — | done |
| R-15 | No scope expansion; 8.4 and 8.5 unchanged; no 8.7 | §4 | diff review | verified |
| R-16 | Verification gates | §7 | verify log | verified |

## 9. Limitations and deviations

* **Changed contract (approved Option A).**
  * `SimilarityScore.semantics` changed type: source and wire format.
  * One 8.1 fixture changed its label value, because the old label is
    unrepresentable. The asserted outcome is unchanged.
* **Evidence.** Synthetic and contract only: no biometric accuracy,
  robustness or compliance claim.
* **Open decisions carried forward.**
  * A lifecycle comparison operation (8.5).
  * Future metrics would each define their own range under
    `uncalibrated_measure`. A new semantics variant would need a decision.
