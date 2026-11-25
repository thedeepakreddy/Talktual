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
| 8.2 Voice analysis foundation | **done, verified** (evidence below) | the Phase 8.2 commit |
| 8.3–8.9 | not started (awaiting authorization) | — |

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
runtime and facade. Wiring them is Phase 8.7.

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
  8.4 and 8.7.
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
  service's concern (8.7: supervision and abandonment).
* **No runtime integration yet.** The pipeline is a library call. There is
  no worker, no queue and no authorization check in 8.2.
* **Wasm** compiles but is not exercised at runtime.
