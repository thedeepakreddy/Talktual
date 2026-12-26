# Phase 8 progress record

Branch: `claude/youthful-cannon-l2se16` (local only, temporary exception
granted by the user; no push, merge or rewrite). Base: `origin/main` at
`12456ab` (Phase 7 merge). Plan: `phase-8-plan.md` (approved with
defaults D2–D7; D1 resolved as this local branch).

## Approved decisions (2026-11-25)

| ID | Decision |
|---|---|
| D1 | Work on local `claude/youthful-cannon-l2se16`; keep `c5320eb`; no push, merge, force-push, rewrite or change to `main` |
| D2 | Real deterministic DSP analyzer, statistical acoustic representation and cosine similarity; acoustic similarity is never presented as speaker identity or biometric recognition; no calibrated identity matching |
| D3 | Profiles in memory only; persistent storage not authorized |
| D4 | Operation-scoped grants on top of the existing session consent; Phase 1 consent purposes unchanged |
| D5 | Bounded supervised voice job service; no Phase 7 pipeline stage; live-stream voice analysis deferred |
| D6 | Creation contracts and a scripted test adapter only; real generation deferred and never represented as implemented |
| D7 | Non-cryptographic FNV-1a fingerprint, documented; never used as a security mechanism |

## Stage status

| Stage | Status | Commit |
|---|---|---|
| 8.0 Reconnaissance and plan | done | `c5320eb` |
| 8.1 Domain and contract foundation | done, verified; accepted by the user | `34ab35c` |
| 8.2 Voice analysis foundation | done, verified; accepted by the user | `7399ab4` |
| 8.3 Representation integrity and characterization comparison (scope A) | done, verified; accepted by the user | `407219b` |
| 8.4 Policy, grants, enrollment, profiles and erasure | done, verified; accepted by the user | `5b7d89c` |
| 8.5 Representation compatibility and comparison integrity | done, verified; accepted by the user | `b21a58c` |
| 8.6 Comparison semantics and evaluation foundation (gap closure, Option A) | done, verified; accepted by the user | `6647091` |
| 8.7 Lifecycle comparison integration (re-scoped; runtime/job service deferred) | **accepted with limitations** by independent re-review at `c273872` (`phase-8-7-review.md`); F-1–F-3 closed | `9cb78e5`, `bb41109`, `58c27c5`, `e4d3a5b`, `c273872` |
| 8.8 Hardening, evaluation and documentation | **accepted with limitations** by independent review at `7f8f627` (`phase-8-8-review.md`); review findings V-1–V-10 addressed in `4062ac8` | `08296d0`, `7f8f627`, `398283e`, `4062ac8` |
| 8.9 Audit and handoff | audit NOT ACCEPTED on A-1 (`f8a1a48`). Owner decision B; A-1 fixed; independent re-check **accepted with limitations** (`phase-8-9-recheck.md`); follow-up verified | `918a947`, `cf02bf6`, `f8a1a48`, `fec9429`, `3a99614`, `b4f0d7a`, `18e1bb2`, `1d6bf84` |

## Phase 8.1 — what exists

Contracts only: no logic beyond validation, no adapter, no runtime
integration, no storage.

**Module `ce-core::voice`** (`crates/ce-core/src/voice/`):

| File | Contents |
|---|---|
| `common.rs` | `VOICE_SCHEMA_VERSION`, error `codes`, `SubjectRef`, `Confidence`, `VoiceLocality`, `ImplementationKind`, `VoiceProvenance`, the `fingerprint` (FNV-1a) |
| `config.rs` | `VoiceSettings` (input limits, resource limits, locality policy): validated, fingerprinted |
| `characteristic.rs` | `CharacteristicId` with 16 prohibited namespaces and 11 built-in ids, values (measured / estimated / unavailable / unsupported), `DescriptiveLabel` kept separate, `VoiceCharacterization` |
| `analysis.rs` | `AnalysisRequest` on CE `AudioBlock`s with shape validation, `InputQuality`, `AnalysisStatus`, `VoiceAnalysis` |
| `representation.rs` | `RepresentationKind`, `RepresentationMeta` (always `Biometric`), validation, `compatibility()`, a value-free `RepresentationSummary` |
| `similarity.rs` | `ComparisonOutcome` (mandatory `uncalibrated` + `not_identity_verification` limitations), named targets only, consistency report |
| `policy.rs` | 12 `VoiceScope`s, `GrantRequest` (no indefinite grant), `VoiceGrant::status_at`, `PolicyDecision` / `DenyReason` |
| `profile.rs` | `VoiceProfile`, `ProfileKind` (`Persistent` refused), status state machine, integrity seal/validate, erasure |
| `enrollment.rs` | state machine, requirements, request and status validation |
| `creation.rs` | typed bounded creation config and requests, transient-only artifacts, adaptation request (contract) |
| `capability.rs` | `VoiceCapabilities` with honesty validation (no identity verification, no transformation, DSP cannot create or produce identity embeddings, consents declared) |
| `event.rs` | `JobState` machine, `VoiceEvent` (always `Operational`), counters, status |

**Changed outside the new module (additive only):**
* `crates/ce-core/src/ids.rs`: 7 new id types (`VoiceProfileId`,
  `RepresentationId`, `VoiceAnalysisId`, `EnrollmentId`, `VoiceGrantId`,
  `VoiceJobId`, `VoiceArtifactId`);
* `crates/ce-core/src/lib.rs`: `pub mod voice`.

Not touched: `EventPayload`, `EngineConfig`, `Command`, `RuntimeHealth`,
runtime and facade. Wiring them is Phase 8.7. *(Note added in 8.8:
the 8.7 re-scope deferred this wiring as D5, with no slot yet.)*

**Tests**:
* `crates/ce-core/tests/voice_contracts.rs`: 18 tests;
* unit tests in `voice/config.rs`: 3 tests.

## Phase 8.1 evidence (run 2026-11-25)

| Command | Result |
|---|---|
| `cargo test -p ce-core --test voice_contracts` | 18 passed, 0 failed |
| `scripts/verify.sh` (fmt, clippy `-D warnings`, tests, rustdoc `-D warnings`, smoke examples, Phase 3–7 gates, 5 cross targets, `cargo deny`) | exit 0, "all gates passed"; no cross target skipped |
| tests, default features (`verify.sh` step) | 433 passed, 0 failed (baseline 412 + 21) |
| tests, all features (`verify.sh` step) | 440 passed, 0 failed |
| `cargo +1.85.0 test --workspace --all-targets` | 433 passed, 0 failed (run before a doc-comment-only link fix) |

A first `verify.sh` run failed at rustdoc: a broken intra-doc link
(`Comparison` → `ComparisonOutcome`). It was fixed, and the full
`verify.sh` was re-run to exit 0.

## Open issues carried forward

* Consent is attested by the host; CE cannot verify who consented.
  Documented; enforcement of grants begins in 8.4.
* `SubjectRef` validation blocks obvious e-mail and phone formats but cannot
  prove that a reference is not personal data.
* Fingerprints detect accidental corruption only (D7).
* No adapter, analyzer, store or runtime code exists yet. Every capability
  beyond contract validation is NOT STARTED.

## Phase 8.2 — voice analysis foundation

Authorized 2026-11-25. The scope given by the user covers:
* real deterministic model-free DSP analysis;
* pitch, energy, spectral and quality measures;
* the statistical acoustic representation, its compatibility validation
  and cosine similarity;
* bounded processing and tests.

### Implemented

New crate **`crates/ce-voice`**. Its dependencies are the workspace crates
`ce-core` and `ce-audio-intel` only; no third-party crate.

| Module | What it does |
|---|---|
| `clip.rs` | `MonoClip`: validates through the 8.1 contract and mixes to mono, counting clipped samples. `Debug` never prints samples. `CancelToken` and `Budget` (deadline) |
| `features.rs` | Two-pass framing: 32 ms power-of-two frames, 10 ms hop. Per frame: level (Phase 3 `power_db`), Hann window and FFT spectrum (Phase 3 `dsp::Fft`), centroid, YIN f0 (FFT cross-correlation difference function, CMNDF, threshold 0.15, parabolic interpolation, 70–500 Hz) and periodicity. Voicing-aware activity gate. Long-term average spectrum. Budget checked every frame |
| `quality.rs` | `InputQuality` with these issues: silence, insufficient speech (active or voiced), noisy (SNR < 15 dB or median HNR < 5 dB), clipping (> 0.1 %), low sample rate (< 16 kHz). Verdict usable / marginal / unusable |
| `analyzer.rs` | `VoiceAnalyzer` trait. `ce.voice.dsp` 1.0.0 computes the 11 built-in characteristics: 9 measured, plus HNR and the energy-peak rate proxy as estimates with heuristic confidence. Minimum-data rules give `Unavailable { reason }` and never invent a value |
| `representation.rs` | `Representer` trait. `ce.voice.stats` 1.0.0 is a 32-value L2-normalized `acoustic_statistics` vector: 24 log bands of the long-term spectrum (level-independent) plus pitch, voicing, energy-range, centroid, tilt and HNR statistics. It refuses below 16 kHz or with too little voiced speech, and never zero-fills |
| `similarity.rs` | `Comparator` trait. `ce.voice.cosine` 1.0.0: f64 cosine; validates both inputs; refuses incompatible ones with the 8.1 compatibility verdict; uncalibrated; always lists the `uncalibrated`, `not_identity_verification` and `condition_sensitive` limitations, and `short_input` under 3 s |
| `pipeline.rs` | `AnalysisPipeline`: validation → capability check → features → quality and eligibility → analyzer → output validation → assembly (`Complete` / `Partial { missing }` / `Rejected { reason }`) → representations (failures reported per kind) → operational diagnostics |
| `scripted.rs` | `ScriptedAnalyzer`, labelled `implementation: scripted`: succeed, fail, delay, non-finite, undeclared, wrong-provenance and panic behaviors, for the failure-path tests |
| `synth.rs` | Synthetic voice-like test signals: harmonic source, vibrato and jitter, tilt, two resonators, syllable envelope with pauses. Not speech |
| `examples/voice_bench.rs` | Reproducible measurements (`phase-8-2-measurements.md`) |

**Other changes:**
* `Cargo.toml`: workspace member and dependency entry `ce-voice`;
* `scripts/verify.sh`: a voice step (release tests and the benchmark),
  and `ce-voice` added to every cross-target and wasm check.

### Not implemented in 8.2 (by scope)

* Grants and policy enforcement, profiles, enrollment, the job service,
  runtime and facade wiring, and `EventPayload` integration. These are
  8.4 and 8.7. *(8.8 note: the job service, runtime and facade wiring
  and `EventPayload` were deferred out of 8.7 as D5.)*
* Identity consistency: the 8.1 contract exists, with no implementation
  (8.5).
* Voice creation and adaptation (8.6), neural embeddings, identity
  verification, profile search, live-stream analysis and persistent
  storage. None of these exists in this phase.

### Defects found by the 8.2 tests and fixed before the commit

1. **The activity gate ignored noise under heavy noise.** The
   "loudest − 30 dB" cap fell below the noise floor, so every frame was
   active, the SNR was unknown and the noise was not flagged.

   The gate now:
   * treats voiced frames as always active;
   * applies floor + min(10 dB, half the range) whenever the clip has at
     least 6 dB of range;
   * counts only unvoiced frames below that threshold as noise.

   Tests: `noise_lowers_the_snr_estimate_and_is_flagged` and
   `quiet_voiced_passages_are_not_mistaken_for_noise`.
2. **Cosine refused valid tiny-magnitude vectors** (norm guard 1e-24). It
   now refuses only zero or non-finite norms. Test:
   `cosine_is_numerically_stable`.

### Phase 8.2 evidence (run 2026-11-25)

| Command | Result |
|---|---|
| `cargo test --release -p ce-voice` | 20 passed, 0 failed |
| `scripts/verify.sh` (fmt, clippy `-D warnings`, tests, rustdoc `-D warnings`, smoke examples, Phase 3–8 gates incl. the new voice step, cross targets iOS / Android / Windows MSVC / macOS / wasm32 with `ce-voice`, `cargo deny`) | exit 0, "all gates passed"; no target skipped |
| tests, default features (`verify.sh` step) | **453 passed, 0 failed** (8.1: 433 + 20) |
| tests, all features (`verify.sh` step) | **460 passed, 0 failed** |
| `cargo +1.85.0 test --workspace --all-targets` | **453 passed, 0 failed** |
| `cargo +1.85.0 check --workspace --all-targets --all-features` | ok |
| repeated: `ce-voice` analysis + `ce-core` voice contracts, release ×5 | 5/5 runs, 38/38 each |
| repeated: `ce-voice` debug ×3 | 3/3 runs, 20/20 each |
| dependency review | `Cargo.lock` adds only the local `ce-voice` package; `cargo tree -p ce-voice` shows `ce-core` and `ce-audio-intel` only; `cargo deny`: licenses, bans, sources and advisories ok |
| Talktual gates | not run: no TypeScript, bridge or Talktual code changed |

**Measured on synthetic signals** (`phase-8-2-measurements.md`):
* pitch error ≤ 0.09 % for 80–480 Hz at 8, 16 and 48 kHz;
* about 5 ms per audio second at 16 kHz and about 23 ms at 48 kHz;
* a 30 s clip takes about 150 ms at 16 kHz and about 0.7 s at 48 kHz;
* benchmark peak RSS about 23 MB.

### Privacy and capability boundaries, checked by tests

| Boundary | Test |
|---|---|
| No audio in results; `MonoClip` `Debug` prints no samples; representation summaries carry no values; results are bounded (< 8 KB) | `results_and_diagnostics_carry_no_audio_and_stay_bounded` |
| Representations are `Biometric` and `acoustic_statistics`, never identity embeddings | `stats_representation_is_valid_biometric_and_l2_normalized` |
| No adapter declares identity verification, creation or transformation; all are in-process and offline; the scripted adapter is labelled scripted | `declared_capabilities_are_honest` |
| Only built-in, non-prohibited characteristics are emitted; no descriptive labels | `declared_capabilities_are_honest` |
| Similarity is uncalibrated, acoustic and lists the not-identity limitation; incompatible inputs are refused | `cosine_similarity_is_uncalibrated_acoustic_and_refuses_incompatible_inputs` |
| A request for identity embeddings is refused (`voice.unsupported`) | `requested_subsets_unknown_ids_and_unsupported_capabilities` |
| Nothing is logged, persisted, sent or put in events | by construction: `ce-voice` has no I/O, no logging and no event emission |

### Limitations and unresolved issues

* **Accuracy on real speech is not validated.** All evidence is synthetic.
  YIN on real voices has octave errors, and creak and breathiness are not
  modelled. The activity gate and quality thresholds are heuristics,
  chosen and checked on synthetic signals only.
* **The HNR estimate saturates at about 30 dB** (r is clamped to 0.999)
  and is an estimate, not a validated HNR measurement.
* **The energy-peak rate is a proxy.** It read about 3.6 per second for a
  4 Hz synthetic envelope. It is not a syllable or speech-rate
  measurement.
* **Spectral measures follow whatever is in the clip**: room, microphone
  and codec all affect them. On the synthetic generator they are
  dominated by its strong fundamental.
* **The representation's group scalings are hand-chosen.** Acoustic
  similarity depends on recording conditions and content, and is not
  identity.
* **Deadlines are cooperative.** They are checked between frames, and
  partial results are never produced from a truncated clip. A
  pathological analyzer that never checks the budget is the job
  service's concern (planned for 8.7; deferred as D5).
* **No runtime integration yet.** The pipeline is a library call. There is
  no worker, no queue and no authorization check in 8.2.
* **Wasm** compiles but is not exercised at runtime.

## Phase 8.3 — representation integrity and characterization comparison

**Authorization and scope.**
* Authorized 2026-11-25 as scope **A**, after a reported conflict: the
  authorization's "profile foundation" framing versus the plan, which puts
  profiles in 8.4.
* The extraction-configuration fingerprint was approved as an additive
  contract change.
* Explicitly excluded: profile management, registry or store, lifecycle
  handling, enrollment, consent enforcement, erasure, runtime wiring and
  anything else in 8.4.

### Implemented

**`ce-core::voice` (additive contract changes):**

| Change | Detail |
|---|---|
| `RepresentationMeta::extraction_fingerprint` | 16 lowercase hex digits. `#[serde(default)]`, so pre-8.3 data deserializes, but an empty or malformed value **fails validation** (`voice.representation_invalid`) and never matches. It is included in `VoiceRepresentation::fingerprint` |
| `extraction_fingerprint_ok` | format check |
| `compatibility()` tightened | two new reasons: `extraction_config_mismatch` (a malformed fingerprint never matches, even itself) and `implementation_kind_mismatch` (real vs scripted). `VoiceProvenance::config_fingerprint` (the whole runtime config) is deliberately **not** compared |
| Characterization comparison contracts | `CharacterizationCompatibility` and `characterization_compatibility` (same schema, analyzer, analyzer version and implementation kind); `CharacteristicDifference` (values with `b − a` / unit mismatch / not comparable / only in A / only in B); `CharacterizationComparison` with mandatory limitations (`descriptive_only`, `not_identity`, `condition_sensitive`, `no_significance_test`) and **no aggregate score**; validation (entries iff compatible, sorted, consistent finite deltas) |
| Update contracts | `UpdateOutcome` (`replaced`, `added`, `kept_older`, `retained`, `no_value`) and `CharacterizationUpdate` |
| Error code | `voice.incompatible_characterizations` |

**`ce-voice`:**

| Change | Detail |
|---|---|
| `StatsExtractionConfig` (`representation.rs`) | every parameter that changes `ce.voice.stats` values, built from the code's own constants |
| `StatsExtractionConfig::canonical` / `fingerprint` | deterministic canonical form `ce.voice.stats.extraction.v1\|…`, FNV-1a 64. Current value `7e44a3beca5067a1`, pinned in a test |
| Constants named | inline extraction parameters became named constants with **unchanged values**: `FRAME_MIN_MS`, `FLOOR_PERCENTILE`, `CENTROID_LO_HZ` / `CENTROID_HI_HZ`, `TILT_LO_HZ` / `TILT_HI_HZ`, `HNR_R_MIN` / `HNR_R_MAX`, `MIN_VOICED` / `MIN_ACTIVE` (now public), `STATS_BAND_*`, `STATS_F0_*`, `STATS_*_SCALE*`. The 8.2 determinism test and the unchanged similarity matrix confirm no value changed |
| `Representer::extraction_fingerprint` (trait method) | `AnalysisPipeline::new` rejects a malformed declaration |
| Pipeline acceptance tightened | a representation is accepted only when its adapter id, implementation kind and extraction fingerprint match the representer's declaration, besides the existing validation. The budget is checked before each representation (`voice.interrupted` reported per kind) |
| `characterization.rs` | `compare` and `update` (rules in the module docs: per characteristic, no averaging, no invention, conditions kept with each value) |
| `scripted.rs` | `ScriptedRepresenter` (values / fail / non-finite / wrong dims / wrong fingerprint / impersonate real) and `ScriptedComparator` (fixed score / fail / claims calibration), both `implementation: scripted` with their own ids and fingerprint, and still bound by the contract checks |
| `examples/voice_bench.rs` | prints the extraction fingerprint and a cross-sample-rate check |
| `scripts/verify.sh` | voice step label now covers 8.2–8.3; same commands, nothing removed |

### Extraction fingerprint scope and versioning (approved D-8.3)

**Included**: parameters that change which frames contribute or what each
value is:
* framing: hop, frame-length rule, Hann window, FFT size rule, mono mix by
  mean;
* pitch: f0 search range, YIN threshold, voicing limit;
* activity gate: absolute floor, floor margin, stationary cap, minimum
  dynamic range, floor percentile;
* spectral: centroid range, tilt range;
* HNR clamps;
* representation: band count, edges and scale, f0 reference and
  percentiles, energy, centroid, tilt and HNR scales.

**Excluded**:
* all of `VoiceSettings`: queue, concurrency, deadlines, stall, result and
  enrollment lifetimes, profile and grant limits, the dimension limit, the
  locality policy, and input limits (which only accept or refuse);
* the eligibility minima;
* the clipping level (quality flags only);
* dimensions and normalization, which are compared separately.

A test changes 10 unrelated settings and shows identical fingerprints and
values, and compatible representations.

**Versioning**:
* any included-parameter change changes the fingerprint (a test mutates
  each of the 23 fields and gets 24 distinct values);
* a canonical-form change bumps `extraction.v1`;
* FNV-1a is non-cryptographic: it separates configurations and is no
  protection against forgery.

### Phase 8.3 evidence (run 2026-11-25)

| Command | Result |
|---|---|
| `cargo test -p ce-core --test voice_integrity_contracts` (new) | 4 passed |
| `cargo test --release -p ce-voice --test integrity` (new) | 12 passed |
| Phase 8.1 contract tests (`voice_contracts`) | 18 passed (fixture gained the new required field; no assertion changed) |
| Phase 8.2 tests (`ce-voice --test analysis`) | 20 passed, unchanged |
| `scripts/verify.sh` (fmt, clippy `-D warnings` all features, tests, rustdoc `-D warnings`, smoke examples, Phase 3–8 gates, cross targets iOS / Android / Windows MSVC / macOS + wasm32 all including `ce-voice`, `cargo deny`) | exit 0, "all gates passed"; no target skipped |
| tests, default features | **469 passed, 0 failed** (8.2: 453 + 16) |
| tests, all features | **476 passed, 0 failed** |
| `cargo +1.85.0 test --workspace --all-targets` | **469 passed, 0 failed** |
| `cargo +1.85.0 check --workspace --all-targets --all-features` | ok |
| repeated: voice contract, analysis and integrity suites, release ×5 | 5/5 runs, 54/54 each |
| after the last full run, only the `verify.sh` step **label** changed | `bash -n` ok; the step's commands re-run (32 tests passed, benchmark ok); `cargo fmt --check` ok |
| dependencies | `Cargo.lock` unchanged since 8.2; `cargo tree -p ce-voice`: `ce-core` and `ce-audio-intel` only; `cargo deny` ok |
| Talktual gates | not run: no Talktual or bridge code changed |

**Measurements** (synthetic; `phase-8-2-measurements.md`, Phase 8.3
addendum): the similarity matrix is unchanged; a cross-rate cosine for the
same signal is 0.94–0.98 for 16 vs 48 kHz.

### Boundaries checked by tests

| Boundary | Test |
|---|---|
| Scripted and real representations are never interchangeable, even with identical values | `incompatible_representations_are_refused_never_coerced` |
| Extraction-config, version, kind, normalization and dimension mismatches are refused with reasons | `incompatible_representations_are_refused_never_coerced` |
| Missing or malformed fingerprint is an error, not a match | `incompatible_representations_are_refused_never_coerced`; `extraction_fingerprints_are_required_and_well_formed` |
| Runtime configuration does not affect compatibility | `unrelated_settings_never_make_representations_incompatible` |
| Representers cannot impersonate a real adapter or change their fingerprint | `the_pipeline_accepts_only_representations_consistent_with_their_declaration` |
| Scripted comparators still obey the score contract (range, no calibration) | `the_scripted_comparator_is_labelled_and_still_bound_by_the_contract` |
| Characterization comparison is per characteristic, deterministic, scoreless and only within one analyzer and version | `comparison_reports_per_characteristic_differences_without_any_score`; `comparison_refuses_different_analyzers_and_handles_missing_values`; `characterization_comparisons_are_descriptive_bounded_and_scoreless` |
| Updates never average or invent; conditions travel with values; incompatible inputs fail | `update_merges_per_characteristic_without_inventing_or_averaging` |
| Representations stay `acoustic_statistics` and biometric; analysis results carry no representation data | `representations_and_characteristics_stay_distinct_concepts` |

No profile, registry, store, grant enforcement, consent change, storage,
search, identity verification or runtime code was added.
`ConsentPurpose` is unchanged.

### Deviations from the plan

* The plan's 8.3 items "representation contracts / metadata /
  compatibility / validation" were mostly delivered in 8.2 at the user's
  instruction. 8.3 added the approved fingerprint and the tightened rules.
* Characterization "updates": the plan names them without detail. 8.3
  defines a minimal deterministic per-characteristic replacement rule (no
  averaging). If another semantics is intended (for example aggregation
  over sessions), it needs a decision.

### Limitations and open questions

* **Sample rate and compatibility (open decision).** The rate is not in
  the fingerprint, by the approved "settings only" scope. The measurement
  shows it materially changes the representation (cosine 0.94–0.98 for an
  identical synthetic signal). Options:
  1. add a rate class to compatibility;
  2. resample to a canonical rate before extraction (changes values, so a
     new version);
  3. accept and document.

  Not decided here.
* An updated characterization can mix values measured on different clips.
  Each value keeps its own conditions, but there is no clip-level
  provenance list yet.
* Cancellation between representations reports the skipped kind and keeps
  an already completed analysis. Whether a late cancellation should
  instead reject the whole analysis is a policy question for the job
  service (planned for 8.7; deferred as D5).
* All evidence remains synthetic; accuracy on real speech is not
  validated.
* The fingerprint is non-cryptographic (D7).

## Phase 8.4 — policy, grants, enrollment, profiles and erasure

**Authorization.** The user authorized it on 2026-11-25 with the "Phase
8.4 Architecture and Claude Authorization" document. Excluded:
* identification, search, verification and biometric authentication;
* cloning and generation;
* live matching and automatic enrollment;
* Talktual or runtime wiring, and phases 8.5–8.7;
* persistence and cloud storage, external calls, downloads and new
  dependencies.

**Full report.** `phase-8-4-report.md` covers the architecture, state and
data-flow diagrams, policy and grant semantics, the enrollment and
profile lifecycle, erasure semantics, storage limits, the threat model,
the test matrix, measurements, limitations, deviations and decisions for
review.

### Implemented (summary)

* **Contracts (`ce-core::voice`, additive):**
  * policy: `PurposeRef`, `RequestContext`, `GRANT_SCHEMA_VERSION`,
    `VoiceGrant::{schema_version, purpose, validate}`, and the deny
    reasons `purpose_mismatch`, `invalid_grant` and `policy_unavailable`;
  * enrollment: the failure reasons `not_authorized`,
    `invalid_representation`, `test_data_refused` and `store_failed`, and
    `EnrollmentOutcome`;
  * `erasure` module: target, cause, state machine and report;
  * `audit` module: `VoiceAuditRecord` and `AuditSubsystem`;
  * the events `authorization`, `profile_read`, `profile_update_refused`
    and `erasure`;
  * the id `VoiceErasureId`, and 7 error codes.
* **`ce-voice::lifecycle`:**
  * `policy` (`evaluate`, `ConsentSource`) and `store` (traits plus
    bounded in-memory stores);
  * `audit` (bounded ring);
  * the `VoiceLifecycle` coordinator: grants, enrollment, profiles and
    erasure;
  * Phase 1 `DataErasure`.
* **Pipeline and benchmark:** `AnalysisPipeline::representation_kinds`, and
  the `lifecycle_bench` example.
* **`verify.sh`:** the voice step label now covers 8.2–8.4, and the step
  also runs `lifecycle_bench`. Nothing was removed.
* **Phase 1 contracts.** `ConsentPurpose` is unchanged, and no 8.1 scope
  was added or redefined. The 8.1 fixture `voice_contracts.rs` gained the
  two new required grant fields; no assertion changed.

### Phase 8.4 evidence (run 2026-11-25)

| Command | Result |
|---|---|
| `scripts/verify.sh` (fmt, clippy `-D warnings` all features, tests, rustdoc `-D warnings`, smoke examples, Phase 3–8 gates, cross targets iOS / Android / Windows MSVC / macOS + wasm32 all including `ce-voice`, `cargo deny`) | exit 0, "all gates passed" (9 min 42 s); 5 cross-target checks, none skipped |
| tests, default features | **518 passed, 0 failed** (8.3: 469 + 49 new) |
| tests, all features | **525 passed, 0 failed** (8.3: 476 + 49) |
| voice step (release `ce-voice` tests, `voice_bench`, `lifecycle_bench`) | 75 passed; both benchmarks ran |
| `cargo +1.85.0 test --workspace --all-targets` | **518 passed, 0 failed** |
| `cargo +1.85.0 check --workspace --all-targets --all-features` | ok |
| lifecycle suites, release ×5 | 5/5 runs, 43/43 each |
| erasure, profile and enrollment race suites, release ×20 | 20/20 runs clean |
| new tests | 49: ce-core contracts 6; ce-voice lifecycle policy 8, enrollment 10, profiles 9, erasure 11, privacy/resources 5 |
| dependencies | `Cargo.lock` unchanged; `cargo tree -p ce-voice`: `ce-core` and `ce-audio-intel` only; `cargo deny`: advisories, bans, licenses, sources ok |
| Talktual gates | not run: no Talktual or bridge code changed |

**Measurements** are in `phase-8-4-report.md` §12 (from `lifecycle_bench`).
In summary:
* about 7.5 ms per enrollment of a 2 s sample (the DSP analysis
  dominates);
* about 12 µs per profile read;
* erasure of 64 profiles in about 0.12 ms, and revocation of a grant
  anchoring 64 profiles in about 0.19 ms.

### Phase 8.4 decisions for review

These are listed in `phase-8-4-report.md` §15. In short:
1. Grant revocation erases anchored profiles (8.1 contract, plan §11 and
   Phase 1 governance).
2. The purpose is an opaque token.
3. Enrollment takes the best sample without averaging.
4. One open enrollment per subject, and a per-subject profile limit.
5. Sample-rate compatibility (still open from 8.3).
6. No automatic retry of blocked erasures.

Also proposed and **not done**: the Phase 1 `ConsentPurpose::VoiceProfile`
doc comment still reads "Reserved: CE implements no voice enrollment". It
was left untouched so as not to edit the Phase 1 contract; a wording
update is proposed. `docs/architecture/privacy.md` has a Phase 8.4 status
note.

## Phase 8.5 — representation compatibility and comparison integrity

**Authorization.** The user authorized it on 2026-11-25 with the "Phase
8.5 plan and Claude prompt". The full report, with the design note
written before implementation, the traceability matrix, policies, tests,
evidence, limitations, deviations and open decisions, is
`phase-8-5-report.md`.

**Summary:**
* `RepresentationMeta.source` (`SourceFormat`: sample rate and source
  channel layout) is required and never defaulted.
* Typed `DescriptorFault`s are checked from metadata before values.
* Six new incompatibility reasons. **Sample rates and source layouts must
  be equal; no conversion exists.** This resolves 8.3 open decision 5.
* Comparators recognize only known extractors (`ExtractorSpec`).
  `decide_comparison` is the staged, fail-closed, deterministic decision,
  run before any value is read.
* The pipeline cross-checks each representation's version and source
  against the real clip.
* Input blocks whose layout contradicts their channel count are refused.
* Enrollment and update refuse incompatible samples before commit, and
  update errors name the reasons.
* No 8.4 lifecycle, consent or audit semantics changed.

**Evidence (2026-11-25):**

| Check | Result |
|---|---|
| `scripts/verify.sh` | exit 0, "all gates passed" |
| Tests, default features | 539 passed, 0 failed |
| Tests, all features | 546 passed, 0 failed |
| Ignored tests | 7 in both runs: the pre-existing Phase 7 audit reproductions |
| MSRV 1.85.0 | 539 passed; all-features check ok |
| Cross targets | 5, compile only, none skipped |
| `cargo deny` | ok |
| Release repeats | ×10 clean |
| New tests | 21 |
| Mutation check | 9/9 caught |
| `Cargo.lock` | unchanged |

**Deviations:**
* one 8.2 assertion changed by the new policy;
* a bounded fix to the 8.1 input layout check;
* the pipeline now checks the representer's version.

All three are described in report §26.

**Open decisions:** a lifecycle comparison operation (an 8.4 policy
change); any future conversion path; rate tolerance. See report §25.

## Phase 8.6 — comparison semantics and evaluation foundation

**Reconnaissance (no changes).** It found that the pairwise comparison
already existed: `Comparator::compare`, cosine (8.2), scripted (8.3) and
the 8.5 metadata-first decision. Three gaps were reported.

**The owner authorized Option A** (gap closure only):
1. **Semantics.** `SimilarityScore.semantics` moves from the shared
   detector `ScoreSemantics::HeuristicConfidence` (a "confidence in
   [0, 1]") to the voice-specific `SimilaritySemantics::UncalibratedMeasure`.
   The shared enum is unchanged.
2. **Tests.** Six comparator-boundary tests: ±∞ and NaN,
   `f32::MAX`-scale values, subnormals, degenerate vectors, shape, seeded
   invariants (seed 86), and the dimension bound.
3. **Contract document.** `docs/architecture/voice-comparison.md`.

**Evidence:**

| Check | Result |
|---|---|
| `scripts/verify.sh` | exit 0 |
| Tests, default features | 545 passed, 0 failed |
| Tests, all features | 552 passed, 0 failed |
| Ignored tests | 7 in both runs: the pre-existing Phase 7 audit reproductions |
| MSRV 1.85.0 | 545 passed; all-features check ok |
| Cross targets | 5, compile only |
| `cargo deny` | ok |
| Release repeats | ×10 clean |
| `Cargo.lock` | unchanged |

**Not added:** a comparator, any identity or search feature, thresholds,
calibration, or lifecycle changes. Phase 8.7 is not started. Details are in
`phase-8-6-report.md`.

## Phase 8.7 — lifecycle comparison integration

**Scope divergence (owner decision).** The original plan's 8.7, runtime
integration and the D5 job service, is **deferred** to a later phase. 8.7
became lifecycle comparison integration, run in stages:
* Stage A: reconnaissance;
* Stage B: design, plus a security amendment;
* Stage C: implementation.

**Implemented:**
* `VoiceLifecycle::compare_with_profile(ctx, profile, probe)`. It needs
  **`compare` + `extract_representation`**: comparison is
  extraction-equivalent, since 32 crafted probes reconstruct the stored
  vector.
* `RepresentationSummary.meta_fingerprint` (FNV; corruption detection,
  not tamper protection), checked before any stored value is read.
* `Comparator::decide`; the comparator injected through
  `LifecycleDeps.comparator`; `VoiceEvent::ProfileCompared { profile }`.
* `Compare` added to the lifecycle's served scopes, an intentional 8.4
  policy change.

**Not implemented:** comparison budgets, rate limits or rounding (deferred
by owner decision), audio-derived probes, profile-to-profile, cross-subject
or multi-grant comparison, thresholds, and identity decisions.

**Evidence:**

| Check | Result |
|---|---|
| `scripts/verify.sh` | exit 0 |
| Tests, default features | 558 passed, 0 failed |
| Tests, all features | 565 passed, 0 failed |
| Ignored tests | 7 in both runs: the pre-existing Phase 7 audit reproductions |
| MSRV 1.85.0 | 558 passed; all-features check ok |
| Cross targets | 5, compile only |
| `cargo deny` | ok |
| Release repeats | ×10 clean |
| Mutation check | 6/6 caught |
| `Cargo.lock` | unchanged |

These results were recorded at `9cb78e5`. Two later corrections:
* the race tests were weaker than this table implied, and the mutation
  check did not cover the refresh write-back (Stage D findings F-1, F-2);
* the `cargo deny` advisories step now fails on the lockfile (new RustSec
  advisories and yanked crates published after `9cb78e5`; CI `gates` red).

**Stage D remediation:**
* **F-1** (integrity): a comparison's metadata-only load followed by an
  anchor-grant suspension could write back stored values that had never
  been verified, and `sweep` wrote back without any check. `refresh` now
  fully verifies a record before any suspension write-back; a failure
  blocks the profile, audits `integrity_mismatch` and writes nothing.
  `sweep` skips such a record and continues.
* **F-2** (evidence): the race tests are replaced by deterministic,
  gate-held schedules that prove linearization at the commit lock.
* **F-3** (documentation): this status, the 8.7 report and
  `voice-comparison.md` §11 step 3 are corrected.

Details are in `phase-8-7-report.md` §11.

**Stage E: ACCEPTED WITH LIMITATIONS.** A fresh-context independent
review (`phase-8-7-review.md`) examined exactly `c273872`:
* `verify.sh` exit 0;
* tests: 562 / 569 passed, 0 failed, 7 ignored;
* MSRV 1.85: 562 passed;
* `cargo deny` ok;
* 11 mutation experiments.

It found no critical, high or medium issue. F-1 and F-3 are closed; F-2
is closed with limitations.

Accepted limitations:
* R-1: the revocation-lock mutation M4 survives; the "stays blocked"
  observation is bounded at 300 ms; update-race schedule 2 has no
  killing mutation;
* R-2: the `Verified` guarantee is local to `refresh`;
* R-3: minor documentation inaccuracies, fixed in 8.8;
* R-4: `SweepReport` has no integrity-blocked count;
* R-5: fingerprints hash the Debug form;
* R-6: integrity failures are audited as `ProfileUpdateRefused`;
* R-7: API changes are recorded as owner-approved;
* the standing owner-decided risks.

The repository has no written Stage E procedure; the owner's Completion
Plan §4 makes the reviewer's recorded disposition the gate, and the owner
may ratify it.

## Phase 8.8 — hardening, evaluation and documentation

* **Scope:** plan §18, §15, §5, §14, §12 and §19.
* **Report and requirements:** `phase-8-8-report.md`; requirement ids are
  in `phase-8-traceability.md`.
* **No dependency or public API change.** The only addition is the
  `ce_voice::eval` module (§5).

**Added:**
* `ce_voice::eval`: the §15 experiments, on synthetic signals only;
* `examples/evaluate_voice.rs`: prints the report and the cost table;
* `tests/evaluation.rs`: the pinned gate (a byte-for-byte snapshot plus
  properties), run by `verify.sh`;
* `tests/serde_roundtrip.rs`: the §14 contract row;
* `docs/phases/phase-8-evaluation.md`;
* `docs/architecture/voice.md`: architecture, the §12 threat model
  checked against code, and residual risks VR-01…VR-07.

**Corrected:**
* the `pipeline.rs` authorization doc: library calls enforce no grant
  (VR-03);
* `privacy.md`, `README.md` and `ARCHITECTURE.md`;
* the 8.7 report, the completion-status severities and plan §18
  (8.7 review R-3);
* the forward references above;
* the `revoke_grant` invariant doc (R-1, M4).

**Recorded for owner decision:**
* F88-1: JSON `f64` drift of a few ulps (would need the `serde_json`
  `float_roundtrip` feature);
* VR-07: the clipping and SNR detector blind spots (an analyzer version
  change);
* R-4 and R-6: public API changes;
* D5: a slot.

**Not evaluated:** creation (E-15). No creator exists.

## Phase 8.9 — audit and handoff

* **Handoff:** `phase-8-handoff.md`.
* **Audit:** `phase-8-audit.md`. A fresh-context auditor examined
  `f8a1a48`:
  * every gate reproduced: `verify.sh` exit 0; 576/583 passed, 7 ignored;
    voice 125; MSRV 576;
  * all 9 authorization and integrity mutations were killed;
  * no facade, runtime, event or Phase 7 change; no new third-party
    crate.
* **Disposition: NOT ACCEPTED**, because of finding A-1 (Medium):
  * plan §11 says withdrawing session consent erases the subject's
    profiles;
  * the lifecycle denies every operation at once but keeps the data
    until the host calls `end_session` or `erase_subject_data`;
  * no earlier report or decision recorded the deviation.
* **A-1 is now recorded** in `voice.md` (VR-08), `privacy.md` and the
  handoff risk register, and it awaits an owner decision.
* **Lower findings:**
  * A-3 to A-7 and A-9 are corrected in the documentation;
  * A-2 (use-limited anchor grant) and A-8 (`list_profiles` skips
    integrity failures silently) are recorded as VR-09 and in the risk
    register.
* **Owner decision on A-1: B (implement erase on withdrawal).**
  * When any operation sees a session's consent as `Revoked`, the session
    is recorded (only via a live grant of that same session).
  * At the next critical section, under the commit lock, every live
    grant of the session is revoked through the `revoke_grant` path.
    Enrollments end, updates are cancelled, and anchored profiles are
    erased with status `Revoked`, all audited.
  * `sweep` also polls the consent of every session that holds a live
    grant.
  * `Denied`, `Unknown` and consent-source errors deny without erasing.
  * A failed grant write leaves the session recorded for a retry.
  * There is no public API change (`revoke_grant` now delegates to a
    crate-private `revoke_locked`).
  * Tests: `lifecycle_consent_withdrawal.rs` (5). The consent part of
    `lifecycle_policy.rs`'s outage test now uses a separate session.
  * Mutation checks W1 to W4 were all killed
    (`evidence/phase-8-9/a1-mutations.txt`).
* **Phase 8 closure (G4)** needs the independent re-check of this change.

**Re-check and closure.**
* The fresh-context re-check of `b4f0d7a` (`phase-8-9-recheck.md`) is
  **ACCEPTED WITH LIMITATIONS**, with no Medium or higher finding.
* Its follow-up `1d6bf84` fixed C-1, C-2 and C-13 with tests, and
  corrected or recorded C-3, C-5 and C-8 to C-12.
* Results at `1d6bf84`:
  * `verify.sh` exit 0: 583/590 passed, 7 ignored; voice 132;
  * MSRV: 583 passed.
* **Phase 8 is closed, accepted with limitations** (`phase-8-closure.md`).
