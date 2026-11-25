# Phase 8.5 report: representation compatibility and comparison integrity

* **Branch:** `claude/youthful-cannon-l2se16` (local only).
* **Starting checkpoint:** `5b7d89c` (Phase 8.4). Clean tree; ancestors
  `407219b`, `7399ab4`, `34ab35c`, `c5320eb`; `origin/main` at `12456ab`.
* **Status:** implemented and verified locally; awaiting review (§17, §28).

This document starts with the **design note and traceability matrix,
written before implementation** (§1–§9).

---

## 1. Architectural inspection (as found at `5b7d89c`)

**Flow from input to comparison:**

1. **Input.**
   * `AnalysisRequest::validate` (8.1) checks rate (8–48 kHz by default),
     channel count (≤ 2 by default), one format, finite samples and
     duration. It **does not check that each block's `layout` agrees with
     its channel count** (the layout field is ignored).
   * `MonoClip` mixes all channels to mono by **mean**. The rule is fixed,
     documented, and pinned in the extraction fingerprint as `mix=mean`.
2. **Representation.** `Representer::extract` (`ce.voice.stats` 1.0.0, or
   the scripted representer) writes a `RepresentationMeta`:
   * schema version, kind, dims, normalization;
   * provenance (adapter, version, implementation kind, locality, runtime
     config fingerprint);
   * source speech, quality, data class;
   * the 8.3 extraction fingerprint.

   **Neither the sample rate nor the channel layout of the source is
   recorded.** `ce.voice.stats` refuses rates below 16 kHz. Band edges are
   in Hz, so the frame length (FFT size) depends on the rate. **No
   resampling exists anywhere.**
3. **Pipeline acceptance** (8.3). A representation is accepted only when:
   * its kind was requested;
   * adapter id, implementation kind and extraction fingerprint match the
     representer's declaration;
   * `validate()` passes.

   The adapter **version** is not checked against the declaration.
4. **Enrollment and update** (8.4). Samples are judged with
   `compatibility()` against the first accepted sample, and updates against
   the stored representation. Then the commit-boundary authorization
   recheck runs, then compare-and-swap.
5. **Comparison.** `Comparator::compare` (`ce.voice.cosine`, scripted):
   1. `validate()` both sides (values included);
   2. `compatibility()`;
   3. score.

   **No lifecycle path compares**: the `compare` scope is denied as
   `restricted` by the 8.4 policy. Comparators are called directly by the
   host or tests on representations the caller already holds (values are
   only obtainable through `profile_representations`, which needs
   `read_profile` + `extract_representation`).
6. **Errors and audit.**
   * Comparators return `Err` for invalid inputs and `Refused {
     compatibility }` for incompatible pairs, and emit no events.
   * Lifecycle refusals are audited with codes only (`enrollment` failure
     `invalid_representation`, `profile_update_refused { code }`).

**Implicit assumptions found:**
* **A1.** Two representations from the same extractor configuration at
  different sample rates were "compatible". The 8.3 measurement shows they
  differ: cosine 0.94–0.98 for an identical synthetic signal at 16 vs
  48 kHz. This was open decision 8.3-5.
* **A2.** Different source channel layouts (mono vs stereo mixed by mean)
  were treated as compatible without being recorded.
* **A3.** An unknown extractor version was compatible with another
  representation claiming the same unknown version. Nothing recognized
  which extractors exist.
* **A4.** Block `layout` metadata could contradict the channel count and
  was silently ignored.
* **A5.** Comparators validated values before deciding compatibility from
  metadata.

## 2. Compatibility descriptor (8.5-B)

**Smallest addition.** The existing `RepresentationMeta` already carries
most of what decides comparability (schema, kind, dims, normalization,
extractor id, version and kind, extraction fingerprint). One field is
added:

```rust
pub struct SourceFormat {
    pub sample_rate_hz: u32,      // rate of the analysed signal (= the input rate; no resampling exists)
    pub layout: ChannelLayout,    // channel layout of the input before the documented mean-to-mono mix
}
RepresentationMeta.source: Option<SourceFormat>   // None = missing → never valid, never compatible
```

**Descriptor** = the metadata `compatibility` reads:
* `schema_version`, `kind`;
* `provenance.{adapter, version, implementation}`;
* `extraction_fingerprint`, `dims`, `normalization`;
* `source`.

Fields deliberately **not** used, and why:
* `provenance.config_fingerprint` (runtime settings: 8.3 decision);
* `locality`;
* `source_speech_ms` and `quality` (conditions, not compatibility; still
  reported as the `short_input` limitation).

**Invariants** (`RepresentationMeta::check_descriptor` → typed
`DescriptorFault`):
* `schema_version == VOICE_SCHEMA_VERSION` (`unsupported_schema_version`);
* `data_class == Biometric` (`not_biometric`);
* extraction fingerprint is 16 lowercase hex digits
  (`malformed_extraction_fingerprint`);
* `1 ≤ dims ≤ max_dims` (`invalid_dimensions`);
* `source` is present (`missing_source_format`);
* `8 000 ≤ sample_rate_hz ≤ 192 000` (the contract bounds of
  `VoiceSettings`) and the layout is canonical: `mono`, `stereo`, or
  `discrete(n)` with 3 ≤ n ≤ 8, since `discrete(1)` and `discrete(2)`
  contradict the canonical names (`invalid_source_format`);
* provenance is well formed (`invalid_provenance`).

The check reads metadata only. Value checks (count = dims, finite, unit
norm) stay in `validate()`, after it.

## 3. Compatibility rules (8.5-C)

| Outcome | When |
|---|---|
| **Compatible** | both descriptors valid, every descriptor field equal (rate and layout included), and the extractor **recognized** by the comparator |
| **Supported conversion** | **none exists.** No resampling, channel conversion or representation conversion exists in the repository, so no rule produces one and no such outcome type is added (no dead code). The mean-to-mono mix is part of extraction, recorded in the descriptor and pinned in the fingerprint. It is never applied between representations. |
| **Incompatible** (typed reasons, sorted, all reported) | any field differs, including the new `sample_rate_mismatch` and `channel_layout_mismatch` |
| **Unknown** | `unknown_schema_version` (either side not the supported schema); `unrecognized_extractor` (pairwise-identical extractor that the comparator does not recognize) |
| **Missing** | `source_format_missing` in `compatibility()`; `missing_source_format` fault (error) at comparator and validation boundaries |
| **Invalid** | `source_format_invalid` in `compatibility()`; typed `DescriptorFault` (error) at boundaries |

**Sample rate:** exact equality. There is no conversion (A1 resolves 8.3
open decision 5 in favour of option 1, as the 8.5 scope prescribes).
**Layout:** exact equality of the source layout (A2).

**Recognition (A3)** uses `ExtractorSpec`:
* the fields are adapter, version, implementation, kind, normalization,
  extraction fingerprint, `dims` (exact, or any for the scripted test
  double) and the lowest supported rate;
* each comparator lists the extractors it recognizes;
* there is **no global registry**;
* `ce.voice.cosine` recognizes `ce.voice.stats` 1.0.0 with the current
  fingerprint, 32 dims, L2, ≥ 16 kHz;
* the scripted comparator recognizes only the scripted representer.

## 4. Decision flow (adapter-neutral, `ce_core::voice::decide_comparison`)

```text
1. check_descriptor(a), check_descriptor(b)  ── fault ─▶ Err(typed DescriptorFault)   (metadata only)
2. compatibility(a, b)                        ── reasons ─▶ Refused{Incompatible}      (metadata only)
3. recognized.any(matches a) && any(matches b) ── no ─▶ Refused{[unrecognized_extractor]}
4. Compatible
```

Comparators run steps 1–4 **before touching values**. Only then do they
validate values (`validate`, an error if malformed) and compute. The flow
is deterministic: a pure function of the two metadata records and the
recognized list.

## 5. Adapter and lifecycle integration (8.5-D)

| Boundary | Change |
|---|---|
| `CosineComparator::compare`, `ScriptedComparator::compare` | `decide_comparison` first; values untouched for refused pairs (A5) |
| `AnalysisPipeline` representation acceptance | additionally requires: provenance **version** = declared version; `source` present and **equal to the actual clip format** (conflicting metadata is rejected) |
| `AnalysisRequest::validate` | every block's `layout` must equal `ChannelLayout::from_channels(channels)` (A4; bounded fix of an 8.1 input check, see §8) |
| Enrollment (sample vs sample) and update (new vs stored) | unchanged code path; `compatibility()` now includes rate, layout and descriptor faults, so a different-rate or different-layout sample is rejected **before** commit. Update errors carry the reasons. |
| Representers | `ce.voice.stats` and the scripted representer write `source` from the clip format |

**Not changed:**
* 8.4 policy, scopes, grants, purposes, enrollment rules, revocation,
  erasure, audit contracts and the commit-boundary recheck;
* Phase 1 consent.

Compatibility is never authorization: every lifecycle path still
authorizes first, and the comparators are not reachable through the
lifecycle. **No lifecycle comparison operation is added**: that would mean
serving the `compare` scope, an 8.4 policy change for the owner (§25).

## 6. Security and privacy

| Risk | Handling |
|---|---|
| Unknown representations | recognition list; unknown schema or extractor refused |
| Malformed metadata | typed faults, metadata-first; never defaulted (`source: None` never valid) |
| Compatibility bypass | both comparators share one decision function; the pipeline, enrollment and update use `compatibility()`; the lifecycle offers no comparison path |
| Inconsistent preprocessing | the extraction fingerprint (8.3) plus the source format; the pipeline checks the representer's claims against the real clip |
| Races and lifecycle invalidation | the decision is pure; lifecycle commits still recheck authorization, state and version under the commit lock |
| Logging and audit leakage | no new events; errors carry reason and fault names only (no values, rates of other subjects, ids or subject references) |

## 7. Test plan (before implementation)

| Area | Cases |
|---|---|
| Descriptor | valid; missing source (also via serde, pre-8.5 JSON); each fault; rate bounds 7 999, 8 000, 192 000, 192 001; layouts `discrete(0/1/2/3/8/9)` |
| Sample rate | equal; 16 vs 48 kHz from the real pipeline; 16 vs 22.05 kHz; below the extractor's minimum (unrecognized) |
| Layout | mono vs mono; mono vs stereo from the real pipeline (stereo input mixed); malformed layouts; block layout contradicting channels |
| Preprocessing | same id and version; version or adapter mismatch; unknown version on both sides (unrecognized); fingerprint mismatch |
| Schema and shape | equal; schema unknown; dims mismatch; dims 0 or over the limit; values ≠ dims |
| Decision | determinism (repeat, argument order); every reason reachable; no `Compatible` with any fault |
| Adapters | compatible pair compared; incompatible refused **without touching values** (NaN values in a refused pair still give `Refused`); invalid descriptor → error; scripted comparator bound by the same rules |
| Pipeline | representer claiming the wrong rate, layout or version, or no source → rejected |
| Lifecycle | enrollment with mixed rates or layouts → `invalid_representation`; update with a different rate → `incompatible_representations`, profile unchanged; concurrent compatible and incompatible updates → only the compatible one can win; revocation during an incompatible update → still erased, nothing committed |
| Audit | refusals leave no values or descriptor values in audit records |
| Regression | every 8.1–8.4 suite |

## 8. API and dependency impact

* **Additive:**
  * `SourceFormat`, `RepresentationMeta.source`;
  * `DescriptorFault`, `RepresentationMeta::check_descriptor`;
  * `ExtractorSpec`, `decide_comparison`;
  * six `IncompatibilityReason` variants;
  * `StatsRepresenter::spec`, `ScriptedRepresenter::spec`;
  * two scripted-representer behaviours (`MissingSource`, `WrongSource`).
* **Source-level changes (like the approved 8.3 fingerprint field):**
  * the struct literal `RepresentationMeta` needs `source`;
  * `ScriptedRepresenter::representation` takes a `SourceFormat`.

  Tests that build these get the field or argument added, with no
  assertion changed.
* **Behavioural tightening:**
  * representations of different rate or layout, or from unrecognized
    extractors, are no longer compared;
  * blocks whose `layout` contradicts their channel count are rejected.
* No dependency, lockfile, platform or MSRV impact expected.

## 9. Requirements traceability matrix

The matrix is filled in during implementation; final status is in §28.

| ID | Requirement (PDF section) | Implementation | Test | Status |
|---|---|---|---|---|
| R-01 | Explicit compatibility descriptor for enrolled and comparison representations (Goals; 8.5-B) | `SourceFormat`, `check_descriptor`, §2 | `descriptor_*` | verified |
| R-02 | Smallest descriptor, field semantics and invariants documented (8.5-B) | §2, rustdoc | — | verified |
| R-03 | Incompatible or incomplete metadata detected before comparison, fail closed, typed (Goals; 8.5-C) | `decide_comparison` | decision tests | verified |
| R-04 | Sample-rate policy: not automatically compatible; no conversion → reject (Policy) | `compatibility`, §3 | rate tests | verified |
| R-05 | Channel and layout policy: no silent collapse; reject (Policy) | `compatibility`, `AnalysisRequest::validate` | layout tests | verified |
| R-06 | Preprocessing id and version: exact, unknown rejected (Policy) | `compatibility` + `ExtractorSpec` | preprocessing tests | verified |
| R-07 | Representation schema and version: unknown rejected (Policy) | `check_descriptor`, `unknown_schema_version` | schema tests | verified |
| R-08 | Dimensionality and format must match (Policy) | `compatibility`, `check_descriptor`, `ExtractorSpec.dims` | shape tests | verified |
| R-09 | Normalization convention where required (Scope) | existing `normalization` field, in the spec | shape tests | verified |
| R-10 | Deterministic, adapter-neutral decision (Goals; 8.5-C) | pure `decide_comparison` in ce-core | determinism test | verified |
| R-11 | Conversions never implicit; supported only if existing and specified (Scope; 8.5-C) | none exists; §3 | rate and layout tests | verified |
| R-12 | Typed reasons for the suggested categories (Suggested reasons) | `IncompatibilityReason`, `DescriptorFault` (map in §15) | reason-reachability test | verified |
| R-13 | Review of normalization and transform consistency; codify only existing behaviour (Scope) | §1 A2/A5; mean mix recorded, not extended | — | verified |
| R-14 | Wire into the scripted representation and comparison adapters (8.5-D) | scripted representer, scripted comparator | adapter tests | verified |
| R-15 | Reject before comparison (8.5-D; Policy) | comparators | refused-without-values test | verified |
| R-16 | Reject before write or commit (8.5-D) | pipeline acceptance, enrollment, update | pipeline and lifecycle tests | verified |
| R-17 | Descriptor validation before value access where practical (Policy) | metadata-first flow | NaN-in-refused-pair test | verified |
| R-18 | Compatibility does not bypass consent, grant, profile or erasure checks (Policy) | no lifecycle changes; order unchanged | lifecycle regression and races | verified |
| R-19 | Concurrent lifecycle recheck intact (Policy) | unchanged commit path | race tests | verified |
| R-20 | Missing, invalid, unknown or conflicting metadata never pass silently (8.5-C) | faults, reasons, pipeline conflict check | descriptor and pipeline tests | verified |
| R-21 | Typed errors reused or narrowly added (8.5-E) | existing codes; new reasons and faults | — | verified |
| R-22 | Logs and audit bounded, no samples, embeddings or unnecessary ids (8.5-E) | no new events; error contexts are names only | audit leakage test | verified |
| R-23 | Errors do not overstate what they reveal (8.5-E) | reasons name fields, not the other side's values | audit and error test | verified |
| T-01…T-09 | Test matrix rows: descriptor, rate, layout, preprocessing, shape, adapter, lifecycle, audit, regression (Test matrix; 8.5-F) | §7 | — | verified |
| A-01 | Design note before implementation (Acceptance) | this §1–§9 | — | done |
| A-02 | Deterministic, typed, fail-closed (Acceptance) | — | decision tests | verified |
| A-03 | 8.4 lifecycle and consent semantics unchanged (Acceptance) | — | 8.4 suites | verified |
| A-04 | All tests pass, none skipped or weakened (Acceptance) | — | verify | verified |
| A-05 | Race tests where integration meets lifecycle (Acceptance) | — | lifecycle race tests | verified |
| A-06 | MSRV and all features verified (Acceptance) | — | `cargo +1.85.0` | verified |
| A-07 | Cross-targets run and recorded as compile-only (Acceptance) | — | verify | verified |
| A-08 | fmt, clippy, rustdoc, smoke, deny, verify script (Acceptance) | — | verify | verified |
| A-09 | Report separates synthetic and contract evidence from biometric accuracy (Acceptance) | §24 | — | verified |
| A-10 | Clean tree, local commit, no push, merge, PR or main change (Acceptance; Git) | — | git | verified |
| S-01 | No persistence, model, external services, downloads or biometric claims (Out of scope) | — | scope audit | verified |
| S-02 | No 8.7 job service, no automatic erasure retries, no erasure-contract change (Out of scope) | — | scope audit | verified |
| S-03 | No Phase 1 consent or 8.4 grant, revocation or enrollment change (Out of scope) | — | scope audit | verified |
| S-04 | No resampling or channel conversion added (Out of scope) | — | scope audit | verified |
| S-05 | No lockfile change or broad refactor (Out of scope) | — | `git diff Cargo.lock` | verified |
| D-01 | Phase report and progress log (8.5-G; Deliverables) | this file, `phase-8-progress.md` | — | verified |
| D-02 | Known limitations and open decisions, especially conversion policy (Completion report) | §24–§25 | — | verified |

---

## 10. Implementation summary (as built)

| Component | Where | Responsibility |
|---|---|---|
| `SourceFormat`, `RepresentationMeta.source` | `ce-core/src/voice/representation.rs` | sample rate and source channel layout of the audio a representation came from; `None` is never valid |
| `DescriptorFault`, `RepresentationMeta::check_descriptor` | same | metadata-only descriptor validation with typed faults; `validate()` runs it before any value check |
| six new `IncompatibilityReason`s; `compatibility()` extended | same | `unknown_schema_version`, `source_format_missing`, `source_format_invalid`, `sample_rate_mismatch`, `channel_layout_mismatch`, `unrecognized_extractor` |
| `ExtractorSpec`, `decide_comparison` | same | per-comparator recognition; the staged, fail-closed, deterministic decision |
| input layout check | `ce-core/src/voice/analysis.rs` | each block's `layout` must agree with its channel count |
| representers | `ce-voice/src/representation.rs`, `scripted.rs` | write `source` from the clip; `StatsRepresenter::spec()`, `ScriptedRepresenter::spec()`; scripted behaviours `MissingSource` and `WrongSource` |
| comparators | `ce-voice/src/similarity.rs`, `scripted.rs` | `decide_comparison` first; values validated and read only for compatible pairs |
| pipeline acceptance | `ce-voice/src/pipeline.rs` | also requires the declared **version** and `source == SourceFormat::of_clip(actual clip)` |
| lifecycle | `ce-voice/src/lifecycle/{enroll,profiles}.rs` | incompatibility carried as a typed verdict. Enrollment ends `invalid_representation` (unchanged). Update errors are `voice.incompatible_representations` with the reason names in context. No authorization, state, version or audit semantics changed. |
| measurement | `ce-voice/examples/voice_bench.rs` | the cross-rate table shows the raw cosine (evidence) and the comparator's verdict (refused) |

## 11. Compatibility policy (final)

| Case | Outcome |
|---|---|
| same schema, kind, extractor id, version and kind, fingerprint, dims, normalization, rate and layout, and the extractor recognized | **compatible**: values validated, then compared |
| different sample rate (any difference, no tolerance) | refused `sample_rate_mismatch` |
| different source layout (for example mono vs stereo, even when the mono mix gives identical values) | refused `channel_layout_mismatch` |
| rate or layout outside the contract, or a non-canonical layout | `source_format_invalid` (pairwise); `invalid_source_format` error (comparator, validation) |
| source format missing (for example pre-8.5 data) | `source_format_missing` (pairwise); `missing_source_format` error |
| unknown schema version | `unknown_schema_version` (pairwise); `voice.unsupported_version` error (comparator, validation) |
| extractor id, version, fingerprint, kind, dims or normalization differ | refused with the existing 8.1/8.3 reasons |
| identical but unrecognized extractor (unknown version or fingerprint, wrong dims or normalization for a known id, rate below the extractor's minimum) | refused `unrecognized_extractor` |
| a supported conversion | **none exists**; none offered (§3) |

**Sample-rate policy.** Rates must be equal. Accepted input rates are
8–48 kHz by default (contract bound 8–192 kHz); `ce.voice.stats` needs
16 kHz or more. Evidence: the raw cosine of the same synthetic signal at
16 vs 48 kHz is 0.94–0.98, and at 16 vs 22.05 kHz 0.98–1.00 (§23).

**Channel and layout policy.** The source layout must be equal. Only
`mono`, `stereo` and `discrete(3..=8)` are valid, and input blocks must
declare a layout consistent with their channel count. The mean-to-mono mix
is an extraction step, recorded in the descriptor and pinned in the
fingerprint. It is not a comparison-time conversion and is not extended.

**Preprocessing and pipeline policy.** Extractor id, version and
implementation kind must be equal, and so must the extraction fingerprint
(all extraction parameters, 8.3). The comparator must recognize the
extractor. Equal dimensions never imply compatibility.

**Schema and dimension policy.** The schema must be the supported one.
`1 ≤ dims ≤ max_dims`, equal on both sides, equal to the recognized
extractor's dims, and equal to the value count.

## 12. Error handling

| Suggested category (PDF) | Contract |
|---|---|
| Missing descriptor | `DescriptorFault::MissingSourceFormat` (`voice.representation_invalid`, context `fault`); `source_format_missing` |
| Invalid descriptor | `InvalidSourceFormat`, `InvalidDimensions`, `MalformedExtractionFingerprint`, `NotBiometric`, `InvalidProvenance`; `source_format_invalid` |
| Unknown representation version | `UnsupportedSchemaVersion` (`voice.unsupported_version`); `unknown_schema_version`; `unrecognized_extractor` |
| Sample-rate incompatible | `sample_rate_mismatch` |
| Channel/layout incompatible | `channel_layout_mismatch`; malformed input layout → `voice.input_invalid` |
| Preprocessing incompatible | `implementation_mismatch`, `version_mismatch`, `extraction_config_mismatch`, `implementation_kind_mismatch`; `unrecognized_extractor` |
| Shape/dimension incompatible | `dimension_mismatch`; `invalid_dimensions`; `unrecognized_extractor` |
| Unsupported conversion | not a separate reason: no conversion exists, so every rate or layout difference is reported by its own reason. A distinct "unsupported conversion" would duplicate it. |

* Existing error codes were reused; no new code was needed.
* Incompatibility is never an operational success: comparators return
  `Refused` (no score), the pipeline records a representation failure,
  enrollment fails and updates return an error.

## 13. Privacy and audit review

* No new events. Comparators remain event-free pure functions. Lifecycle
  refusals keep their 8.4 audit events, with codes only.
* Errors name reasons and faults (field names). They never carry values,
  rates, ids, subject references or the other side's metadata. Tests check
  that an update refusal's error and every audit record contain no rate
  value, `sample_rate` key or `values` key.
* A compatibility verdict reveals only that two descriptors differ in a
  named field, and only to a caller that already holds both
  representations.

## 14. Threat considerations

| Threat | Mitigation | Test |
|---|---|---|
| Cross-condition comparison read as similarity | exact rate and layout | `only_equal_rates_and_layouts_are_compared` |
| Forged or unknown extractor | recognition, version check in the pipeline | `unknown_extractor_versions_are_refused_even_when_they_agree`, `the_pipeline_rejects_a_version_other_than_the_declared_one` |
| Representer misstating its source | pipeline cross-check against the real clip | `the_pipeline_rejects_representers_that_misstate_their_source` |
| Malformed or legacy metadata | typed faults, no defaults | `a_valid_descriptor_is_accepted_and_every_fault_is_typed`, `pre_8_5_data_deserializes_without_a_source_and_is_never_usable` |
| Contradictory input channel metadata | input check | `input_blocks_whose_layout_contradicts_their_channels_are_refused` |
| Values processed for a refused pair | metadata-first decision | `refused_pairs_are_decided_from_metadata_without_reading_values` |
| Incompatible data committed to a profile | the enrollment and update verdict before commit | `enrollment_refuses_samples_of_another_rate_or_layout_before_commit`, `updates_of_another_rate_are_refused_with_reasons_and_change_nothing` |
| Race between compatible and incompatible updates | compare-and-swap; incompatible never commits | `racing_compatible_and_incompatible_updates_commit_only_a_compatible_one` |
| Compatibility used as authorization | lifecycle authorization unchanged and first | `revocation_during_an_incompatible_update_still_erases_and_commits_nothing` |
| Stored descriptor tampering | the source is in the summary fingerprint checked at read | `the_source_format_is_covered_by_the_profile_integrity_fingerprint` |

## 15. Test quality review

Each core check was removed in turn (a temporary edit, then restored), and
the new suites were re-run. **Every mutation was caught:**
* rate check;
* layout check;
* recognition;
* missing-source acceptance;
* values-before-metadata in cosine;
* pipeline source check;
* pipeline version check;
* input layout check;
* update reason propagation.

**What the tests do not show:**
* behaviour on real speech or real multichannel recordings;
* whether equal-format representations are meaningfully comparable for
  any biometric purpose;
* exhaustive pairs of rates;
* runtime behaviour on the cross targets.

**Concurrency tests:**
* the update race uses 6 real threads released by a barrier. The pipeline
  lock serializes analyses, so the commits race on compare-and-swap, which
  is the boundary 8.5 touches;
* the revocation race is forced by the gated real analyzer.

## 16. Test matrix and exact results

| Suite (new) | Tests | Covers |
|---|---|---|
| `ce-core/tests/voice_compat_contracts.rs` | 8 | every descriptor fault and its code; rate bounds 7 999 / 8 000 / 192 000 / 192 001 / 0; layouts `discrete(0/1/2/3/8/9)`; pre-8.5 JSON without `source`; malformed layout JSON; pairwise rate, layout, schema and source reasons; recognition field by field; staged decision (errors, reasons, unrecognized); determinism and symmetry; reason names; input blocks with contradictory layout |
| `ce-voice/tests/compatibility.rs` | 13 | the real source format recorded (16 / 48 / 22.05 kHz; mono, stereo, 3 channels); only equal rate and layout compared (including identical stereo-mix values); 8 kHz rejected by the extractor and unrecognized; unknown versions and fingerprints; refused pairs decided without reading values (NaN); missing and invalid descriptors as typed errors; scripted comparator under the same contract (a failing comparator never runs for refused pairs); the pipeline rejecting missing or wrong source and a misversioned representer; enrollment with mixed rate or layout; update with another rate (reasons, no change, audit by code only); a 6-thread compatible vs incompatible update race; revocation during an incompatible update; the source in the integrity fingerprint |

**Existing suites:** all pass. Fixture updates only:
* the required `source` field in 2 ce-core fixtures;
* a `SourceFormat` argument at 4 scripted-helper call sites in
  `ce-voice/tests/integrity.rs`.

One assertion in `ce-voice/tests/analysis.rs` was **changed by the new
policy** (§26).

## 17. Verification gates (run 2026-11-25)

| Gate | Command | Result |
|---|---|---|
| Full gate | `scripts/verify.sh` | exit 0, "all gates passed" (8 min 52 s) |
| Format | `cargo fmt --check` (in verify) | ok |
| Clippy | all targets, all features, `-D warnings` (in verify) | ok |
| Tests, default features | verify | **539 passed, 0 failed, 7 ignored** (8.4: 518 + 21 new) |
| Tests, all features | verify | **546 passed, 0 failed, 7 ignored** |
| Ignored | — | the 7 are the Phase 7 audit reproductions (`orchestration_audit.rs`, `#[ignore]` at the 8.4 checkpoint), unchanged. Model-dependent adapter tests are excluded from the workspace run as before. |
| Rustdoc | `-D warnings` (in verify) | ok |
| Smoke examples and Phase 3–7 gates | verify | ok |
| Voice step | release `ce-voice` tests, `voice_bench`, `lifecycle_bench` | 88 passed |
| MSRV | `cargo +1.85.0 test --workspace --all-targets` | **539 passed, 0 failed, 7 ignored** |
| MSRV, all features | `cargo +1.85.0 check --workspace --all-targets --all-features` | ok |
| Licences and advisories | `cargo deny` (in verify) | advisories, bans, licenses and sources all ok |
| Repeated release runs | compatibility + lifecycle enrollment, profile and erasure suites ×10 | 10/10 clean, 43 tests each |
| Talktual gates | — | not run: no Talktual or bridge code changed |

## 18. Cross-target results

`scripts/verify.sh` ran `cargo check` (**compile only**) for 5 targets,
with none skipped:
* iOS, Android, Windows MSVC and macOS: the workspace crates including
  `ce-voice`;
* wasm32-unknown-unknown: the core crates including `ce-voice`.

**No runtime testing on any of these targets.** Tests ran on Linux x86-64
only.

## 19. Dependencies and lockfile

No dependency added or changed. `Cargo.lock` is unchanged, and `cargo tree
-p ce-voice` still shows only `ce-core` and `ce-audio-intel`.

## 20. Performance

* The decision is a metadata comparison, O(fields + |recognized|); no
  separate timing was taken.
* `voice_bench` (release) re-ran with an **identical** same-rate
  similarity matrix and identical cross-rate raw cosines to the 8.3
  addendum. Extraction values are unchanged.

## 21. Phase objective, scope and starting point

These are covered by the header and §1–§9. Objective: resolve the 8.3
compatibility boundary with an explicit, versioned, fail-closed descriptor
contract.

## 22. Branch and Git state

See §29–§31 and the completion handoff.

## 23. Measurements cited

From `voice_bench` (release, synthetic). Raw cosine of `ce.voice.stats`
values for the same synthetic signal:
* 16 vs 48 kHz: 0.9801, 0.9817, 0.9818, 0.9383, 0.9409;
* 16 vs 22.05 kHz: 0.9974, 0.9981, 0.9868, 0.9970, 0.9791.

The comparator refuses every one of these pairs (`sample_rate_mismatch`).
**These are synthetic signals, not speech.**

## 24. Known limitations

* **Evidence.** Synthetic and contract tests only. Nothing here shows
  biometric accuracy, real-world robustness, regulatory compliance or
  production readiness.
* **Scope of the descriptor.** It describes the source format and the
  extractor. It does not describe recording conditions (device, room,
  noise), which still affect scores and are still reported as the
  `condition_sensitive` limitation.
* **Recognition** lists are per comparator and hard-coded to the
  extractors that exist. A new extractor version needs an explicit list
  update.
* **Scripted test double.** Its spec accepts any dims, which is
  acceptable for a test double only.
* **No lifecycle comparison operation.** The `compare` scope is still
  denied by the 8.4 policy, so comparisons happen on representations a
  caller already obtained under `read_profile` + `extract_representation`.
* **Channel layout.** The source layout is all the descriptor records.
  Channel positions are not, and are unknown for `discrete(n)`.

## 25. Open decisions

1. **A lifecycle comparison operation** (serving the `compare` scope, with
   both items' grants). This would change the 8.4 policy and needs an
   owner decision.
2. **Conversions.** Any future resampling or channel conversion would need
   explicit specification, a new compatibility outcome and tests. It is
   deliberately absent.
3. **Rate tolerance.** Exact equality is used (16 000 ≠ 16 001). Rate
   classes would be a new policy.

## 26. Deviations

* **One existing 8.2 assertion was changed** (`ce-voice/tests/analysis.rs`):
  * Before, two zero vectors declared `normalization: none` under the
    `ce.voice.stats` id failed with `representation_invalid` when their
    values were read.
  * Under 8.5 the descriptor is unrecognized, and the pair is refused
    (`unrecognized_extractor`) before values are read.
  * The assertion now expects that refusal. A new assertion keeps the
    original intent on a recognized descriptor: zero values declared L2
    are still a `representation_invalid` error.
* **A bounded fix to the 8.1 input check:**
  * `AnalysisRequest::validate` now refuses blocks whose `layout`
    contradicts their channel count;
  * before, the layout field was ignored;
  * this is needed so the channel-layout descriptor rests on consistent
    input (A4).
* **The pipeline now also checks the provenance version** against the
  representer's declaration (A3). No existing behaviour depended on a
  mismatch.
* **No separate "unsupported conversion" reason** (§12).
* **No `ce-testkit` changes.** Shared test support is still the ce-voice
  test harness.
* **The source-breaking additions listed in §8:**
  * the struct literal `RepresentationMeta` needs `source`;
  * `ScriptedRepresenter::representation` takes a `SourceFormat`.

## 27. Scope audit

* **Not added:**
  * persistence, models, downloads or external calls;
  * the 8.7 job service;
  * resampling or channel conversion;
  * automatic erasure retries.
* **Unchanged:** consent purposes, scopes, grant, purpose, enrollment,
  revocation and erasure semantics, and the audit contracts.
* **Tests:** none deleted or skipped (the 7 ignores predate 8.5). One
  assertion changed, as stated in §26.
* **Lockfile:** unchanged.

## 28. Final traceability

Every R-, T-, A-, S- and D- entry of §9 is **implemented and verified**.
Each was re-checked against the code, tests and gate evidence above:
* R-01–R-23: §2–§5 and §10–§13, with the tests named in §14 and §16;
* T-01–T-09: §16;
* A-01–A-10: §1–§9 and §17–§18;
* S-01–S-05: §19 and §27;
* D-01 and D-02: this report, `phase-8-progress.md`, and §24–§25.

**Notes on three entries:**
* R-11 (conversions) is satisfied by documenting that none exists.
* R-12 maps "unsupported conversion" onto the specific reasons (§12).
* R-18 is verified by unchanged lifecycle code paths plus the revocation
  race test. No lifecycle comparison operation exists to test (§25.1).

No requirement is blocked or unverified.

## 29–32. Commit, working tree, push and merge status, stop

The final local commit hash is given in the completion handoff, as this
file is part of that commit. The working tree is clean after the commit.
**No push, merge, PR or change to `main`.** Work stops at the Phase 8.5
review boundary.
