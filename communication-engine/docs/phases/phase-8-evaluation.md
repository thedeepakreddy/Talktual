# Phase 8.8 evaluation: voice analysis, representation, similarity and lifecycle (synthetic only)

**Read this first.**
* Every number here comes from signals **generated in code**
  (`ce_voice::synth`, `ce_audio_intel::synth`): harmonic tones through two
  resonators, with a syllabic envelope and pauses, plus seeded noise.
* They are **not speech and not anyone's voice**. No recording, dataset,
  download or model was used.
* Nothing here is evidence of accuracy on real voices, of speaker
  identity, or of biometric performance or fairness.
* Similarity scores are acoustic, **uncalibrated** measurements of
  synthetic generator settings.

## Method

| Item | Value |
|---|---|
| Plan | `phase-8-plan.md` §15. Requirement ids E-01…E-19 are in `phase-8-traceability.md`. |
| Code | `crates/ce-voice/src/eval.rs` (experiments and the report), `examples/evaluate_voice.rs` (prints this), `tests/evaluation.rs` (the pinned gate) |
| Reproduce | `cargo run --release -p ce-voice --example evaluate_voice` |
| Determinism | everything except the cost table is deterministic: seeded generators, no clock, no timing |
| Pinned gate | `tests/evaluation.rs`, run by `scripts/verify.sh` |
| Host for the cost table | Linux x86_64 cloud container, 4 logical CPUs, single thread, release build |

**The pinned gate has two layers:**
1. A **snapshot**: the deterministic tables below must equal
   `tests/data/evaluation.snapshot.md` byte for byte. They were recorded
   on x86_64 Linux and rounded to the printed precision.
2. **Properties** that hold whatever the exact numbers:
   * pitch error < 0.5 % on the whole grid;
   * monotone degradation with noise, within a 0.01 percentage-point
     resolution, and at least ×10 overall, ending in rejection at 0 dB;
   * `Noisy` flagged from 15 dB down when pauses exist;
   * full-scale clipping flagged;
   * voiced share within 0.05 of the truth;
   * every no-voice input rejected;
   * representation determinism, and rejection of every malformed copy;
   * cross-rate pairs refused;
   * all scores uncalibrated;
   * lowest within-generator score > highest between-generator score;
   * every lifecycle scenario equal to its contract expectation.

## Results (deterministic, pinned)

## E-01 Pitch error over f0 and sample rate (3 s clips)

| condition | rate | f0 Hz | measured Hz | error Hz | error % | voiced ratio | SNR est. dB | clipped | verdict | issues | rejected |
|---|---|---|---|---|---|---|---|---|---|---|---|
| f0 80 | 8000 | 80 | 80.02 | 0.02 | 0.031 | 0.944 | 107.5 | 0.0000 | Marginal | [LowSampleRate] | false |
| f0 110 | 8000 | 110 | 110.02 | 0.02 | 0.014 | 0.956 | 107.5 | 0.0000 | Marginal | [LowSampleRate] | false |
| f0 160 | 8000 | 160 | 160.04 | 0.04 | 0.028 | 0.956 | 106.4 | 0.0000 | Marginal | [LowSampleRate] | false |
| f0 230 | 8000 | 230 | 230.08 | 0.08 | 0.033 | 0.964 | 106.2 | 0.0000 | Marginal | [LowSampleRate] | false |
| f0 330 | 8000 | 330 | 330.29 | 0.29 | 0.088 | 0.976 | 106.1 | 0.0000 | Marginal | [LowSampleRate] | false |
| f0 400 | 8000 | 400 | 400.39 | 0.39 | 0.097 | 0.976 | 107.8 | 0.0000 | Marginal | [LowSampleRate] | false |
| f0 80 | 16000 | 80 | 80.02 | 0.02 | 0.019 | 0.951 | 75.6 | 0.0000 | Usable | [] | false |
| f0 110 | 16000 | 110 | 110.01 | 0.01 | 0.013 | 0.963 | 76.9 | 0.0000 | Usable | [] | false |
| f0 160 | 16000 | 160 | 160.02 | 0.02 | 0.010 | 0.963 | 77.1 | 0.0000 | Usable | [] | false |
| f0 230 | 16000 | 230 | 230.02 | 0.02 | 0.007 | 0.972 | 75.0 | 0.0000 | Usable | [] | false |
| f0 330 | 16000 | 330 | 330.03 | 0.03 | 0.008 | 0.976 | 105.7 | 0.0000 | Usable | [] | false |
| f0 400 | 16000 | 400 | 400.11 | 0.11 | 0.027 | 0.984 | 62.5 | 0.0000 | Usable | [] | false |
| f0 80 | 48000 | 80 | 80.01 | 0.01 | 0.013 | 0.940 | 62.7 | 0.0000 | Usable | [] | false |
| f0 110 | 48000 | 110 | 110.01 | 0.01 | 0.012 | 0.952 | 61.6 | 0.0000 | Usable | [] | false |
| f0 160 | 48000 | 160 | 160.01 | 0.01 | 0.005 | 0.956 | 105.3 | 0.0000 | Usable | [] | false |
| f0 230 | 48000 | 230 | 230.01 | 0.01 | 0.003 | 0.964 | 105.3 | 0.0000 | Usable | [] | false |
| f0 330 | 48000 | 330 | 330.01 | 0.01 | 0.002 | 0.976 | 105.3 | 0.0000 | Usable | [] | false |
| f0 400 | 48000 | 400 | 400.02 | 0.02 | 0.004 | 0.976 | 107.3 | 0.0000 | Usable | [] | false |

## E-02 Jitter and level (f0 160 Hz, 16 kHz)

| condition | rate | f0 Hz | measured Hz | error Hz | error % | voiced ratio | SNR est. dB | clipped | verdict | issues | rejected |
|---|---|---|---|---|---|---|---|---|---|---|---|
| jitter 0.0 % | 16000 | 160 | 160.02 | 0.02 | 0.010 | 0.963 | 77.1 | 0.0000 | Usable | [] | false |
| jitter 0.5 % | 16000 | 160 | 160.03 | 0.03 | 0.016 | 0.956 | 105.9 | 0.0000 | Usable | [] | false |
| jitter 1.0 % | 16000 | 160 | 160.05 | 0.05 | 0.031 | 0.956 | 105.8 | 0.0000 | Usable | [] | false |
| jitter 2.0 % | 16000 | 160 | 160.08 | 0.08 | 0.047 | 0.956 | 105.8 | 0.0000 | Usable | [] | false |
| jitter 4.0 % | 16000 | 160 | 159.99 | 0.01 | 0.008 | 0.956 | 105.7 | 0.0000 | Usable | [] | false |
| peak 0.01 | 16000 | 160 | 160.02 | 0.02 | 0.010 | 0.971 | 30.7 | 0.0000 | Usable | [] | false |
| peak 0.05 | 16000 | 160 | 160.02 | 0.02 | 0.010 | 0.963 | 76.6 | 0.0000 | Usable | [] | false |
| peak 0.2 | 16000 | 160 | 160.02 | 0.02 | 0.010 | 0.963 | 77.1 | 0.0000 | Usable | [] | false |
| peak 0.5 | 16000 | 160 | 160.02 | 0.02 | 0.010 | 0.963 | 77.1 | 0.0000 | Usable | [] | false |
| peak 0.9 | 16000 | 160 | 160.02 | 0.02 | 0.010 | 0.963 | 77.1 | 0.0000 | Usable | [] | false |

## E-03 White noise at set SNRs (f0 160 Hz, 16 kHz; steady and paused signals)

| condition | rate | f0 Hz | measured Hz | error Hz | error % | voiced ratio | SNR est. dB | clipped | verdict | issues | rejected |
|---|---|---|---|---|---|---|---|---|---|---|---|
| steady, clean | 16000 | 160 | 160.01 | 0.01 | 0.005 | 1.000 | — | 0.0000 | Usable | [] | false |
| steady, SNR 30 dB | 16000 | 160 | 160.01 | 0.01 | 0.006 | 1.000 | — | 0.0000 | Usable | [] | false |
| steady, SNR 20 dB | 16000 | 160 | 160.04 | 0.04 | 0.025 | 1.000 | — | 0.0000 | Usable | [] | false |
| steady, SNR 15 dB | 16000 | 160 | 160.10 | 0.10 | 0.060 | 1.000 | — | 0.0000 | Usable | [] | false |
| steady, SNR 10 dB | 16000 | 160 | 160.97 | 0.97 | 0.609 | 1.000 | — | 0.0000 | Usable | [] | false |
| steady, SNR 5 dB | 16000 | 160 | 158.43 | 1.57 | 0.984 | 0.970 | — | 0.0000 | Usable | [] | false |
| steady, SNR 0 dB | 16000 | 160 | — | — | — | — | — | 0.0000 | Unusable | [InsufficientSpeech] | true |
| paused, clean | 16000 | 160 | 160.02 | 0.02 | 0.010 | 0.963 | 77.1 | 0.0000 | Usable | [] | false |
| paused, SNR 30 dB | 16000 | 160 | 160.02 | 0.02 | 0.010 | 0.963 | 30.8 | 0.0000 | Usable | [] | false |
| paused, SNR 20 dB | 16000 | 160 | 160.04 | 0.04 | 0.024 | 0.971 | 20.5 | 0.0000 | Usable | [] | false |
| paused, SNR 15 dB | 16000 | 160 | 160.12 | 0.12 | 0.078 | 1.000 | 13.7 | 0.0000 | Marginal | [Noisy] | false |
| paused, SNR 10 dB | 16000 | 160 | 160.22 | 0.22 | 0.139 | 1.000 | 10.4 | 0.0000 | Marginal | [Noisy] | false |
| paused, SNR 5 dB | 16000 | 160 | 160.90 | 0.90 | 0.563 | 0.873 | 5.4 | 0.0000 | Marginal | [Noisy] | false |
| paused, SNR 0 dB | 16000 | 160 | — | — | — | — | — | 0.0000 | Unusable | [InsufficientSpeech] | true |

## E-04 Clipping (peak 0.9, f0 160 Hz, 16 kHz)

| condition | rate | f0 Hz | measured Hz | error Hz | error % | voiced ratio | SNR est. dB | clipped | verdict | issues | rejected |
|---|---|---|---|---|---|---|---|---|---|---|---|
| unclipped | 16000 | 160 | 160.02 | 0.02 | 0.010 | 0.963 | 77.1 | 0.0000 | Usable | [] | false |
| saturated, 1.5× full scale | 16000 | 160 | 160.02 | 0.02 | 0.009 | 0.963 | 76.7 | 0.0748 | Marginal | [Clipping] | false |
| saturated, 3× full scale | 16000 | 160 | 160.01 | 0.01 | 0.006 | 0.963 | 73.8 | 0.3552 | Marginal | [Clipping] | false |
| saturated, 10× full scale | 16000 | 160 | 160.01 | 0.01 | 0.005 | 0.956 | 119.6 | 0.7202 | Marginal | [Clipping] | false |
| limited at 0.5 (below full scale) | 16000 | 160 | 160.01 | 0.01 | 0.009 | 0.963 | 76.1 | 0.0000 | Usable | [] | false |
| limited at 0.1 (below full scale) | 16000 | 160 | 160.01 | 0.01 | 0.006 | 0.963 | 65.7 | 0.0000 | Usable | [] | false |

## E-05 Voiced share against known tone spans (4 s, 500 ms spans)

| condition | true tone share | active share | voiced share | abs. error | reported `pitch.voiced_ratio` |
|---|---|---|---|---|---|
| 8/8 tone | 1.000 | 1.000 | 1.000 | 0.000 | 1.000 |
| 6/8 tone | 0.750 | 0.763 | 0.746 | 0.004 | 0.977 |
| 4/8 tone | 0.500 | 0.526 | 0.489 | 0.011 | 0.928 |
| 2/8 tone | 0.250 | 0.259 | 0.242 | 0.008 | 0.932 |
| 1/8 tone | 0.125 | 0.126 | 0.118 | 0.007 | — |

## E-06 Inputs with no voice

| condition | rate | f0 Hz | measured Hz | error Hz | error % | voiced ratio | SNR est. dB | clipped | verdict | issues | rejected |
|---|---|---|---|---|---|---|---|---|---|---|---|
| digital silence | 16000 | — | — | — | — | — | — | 0.0000 | Unusable | [InsufficientSpeech, Silence] | true |
| white noise 0.1 | 16000 | — | — | — | — | — | — | 0.0000 | Unusable | [InsufficientSpeech] | true |
| pink noise 0.1 | 16000 | — | — | — | — | — | 2.6 | 0.0000 | Unusable | [InsufficientSpeech, Noisy] | true |
| 150 ms voice burst | 16000 | — | — | — | — | — | — | 0.0000 | Unusable | [InsufficientSpeech] | true |

## E-07, E-08 Representation determinism and validation

* `ce.voice.stats` version 1.0.0, 32 dims; 3 identical analyses: values bit-identical true, all fingerprints equal true; valid representation accepted true.

| malformed copy | rejected by `validate` (structural) |
|---|---|
| one value removed (dims mismatch) | true |
| declared dims changed | true |
| NaN value | true |
| infinite value | true |
| not unit length | true |
| version emptied | true |
| schema version changed | true |

## E-09, E-12 Compatibility matrix (cosine comparator)

| rate | `acoustic_statistics` extraction |
|---|---|
| 8000 | not extracted: `voice.representation_invalid` |
| 16000 | extracted |
| 48000 | extracted |

| a rate | b rate | verdict |
|---|---|---|
| 16000 | 16000 | compared |
| 16000 | 48000 | refused: SampleRateMismatch |
| 48000 | 16000 | refused: SampleRateMismatch |
| 48000 | 48000 | compared |

## E-11, E-13 Similarity on synthetic generators (not identity)

4 samples per generator (seeds 1..=4), 3 s at 16 kHz; 120 scores, all `calibrated: false`: true.

| generator | within min | within mean |
|---|---|---|
| G1 f0 120 | 0.9995 | 0.9997 |
| G2 f0 180 | 0.9994 | 0.9997 |
| G3 f0 120 bright | 0.9973 | 0.9991 |
| G4 f0 240 F1 850 F2 2200 | 0.9972 | 0.9990 |

| generator a | generator b | between max | between mean |
|---|---|---|---|
| G1 f0 120 | G2 f0 180 | 0.8826 | 0.8760 |
| G1 f0 120 | G3 f0 120 bright | 0.9432 | 0.9309 |
| G1 f0 120 | G4 f0 240 F1 850 F2 2200 | 0.7524 | 0.7339 |
| G2 f0 180 | G3 f0 120 bright | 0.8428 | 0.8306 |
| G2 f0 180 | G4 f0 240 F1 850 F2 2200 | 0.7776 | 0.7706 |
| G3 f0 120 bright | G4 f0 240 F1 850 F2 2200 | 0.7766 | 0.7576 |

Lowest within-generator score 0.9972; highest between-generator score 0.9432.

## E-14 Enrollment lifecycle and policy scenarios

| scenario | expected | observed | match |
|---|---|---|---|
| grant {enroll, read_profile, delete}; one 2 s synthetic sample | accepted 1; Completed; profile Active | accepted 1; Completed; profile Active | true |
| grant without `enroll` | denied: ScopeNotGranted | denied: ScopeNotGranted | true |
| grant revoked before enrollment | denied: GrantRevoked | denied: GrantRevoked | true |
| grant past its TTL | denied: GrantExpired | denied: GrantExpired | true |
| session consent withdrawn after the grant | denied: SessionConsentMissing | denied: SessionConsentMissing | true |
| subj-a presents subj-b's grant | denied: SubjectMismatch | denied: SubjectMismatch | true |
| enrollment request names subj-a, caller context is subj-b | error: voice.input_invalid | error: voice.input_invalid | true |
| one sample of digital silence, then finish | rejected 1, accepted 0; Failed; no profile | rejected 1, accepted 0; Failed; no profile | true |
| cancel while awaiting input | Cancelled | Cancelled | true |
| delete an enrolled profile (`delete` scope) | erasure Completed, 1 profile(s) erased; then voice.profile_unavailable | erasure Completed, 1 profile(s) erased; then voice.profile_unavailable | true |
| revoke the grant that anchors an enrolled profile | erasure Completed, 1 profile(s) erased; then voice.profile_unavailable | erasure Completed, 1 profile(s) erased; then voice.profile_unavailable | true |

## Pipeline cost per second of audio (E-10; measured, not pinned)

§15 lists cost under Representation. The measurement covers the whole
pipeline (analysis plus representation extraction), so it is an upper
bound on representation cost.

host: linux x86_64, 4 logical CPUs; single thread; median of 7 runs

| rate | clip s | median ms | ms per audio s |
|---|---|---|---|
| 8000 | 1 | 2.50 | 2.50 |
| 8000 | 5 | 12.68 | 2.54 |
| 8000 | 10 | 25.45 | 2.54 |
| 16000 | 1 | 5.37 | 5.37 |
| 16000 | 5 | 27.55 | 5.51 |
| 16000 | 10 | 55.33 | 5.53 |
| 48000 | 1 | 24.72 | 24.72 |
| 48000 | 5 | 127.30 | 25.46 |
| 48000 | 10 | 256.52 | 25.65 |

Timing depends on the host and is reported for scale only. Cost is
roughly linear in clip length, and about 4.6× higher at 48 kHz than at
16 kHz.

## Findings

* **Pitch (E-01, E-02).** Median-f0 error is below 0.1 % across 80–400 Hz
  at 8, 16 and 48 kHz, with jitter up to 4 % and peak levels from 0.01 to
  0.9. This is a property of clean synthetic harmonic tones, **not** a
  real-speech accuracy figure.
* **Noise (E-03).** Error grows monotonically as SNR falls (0.005 % clean
  to about 1 % at 5 dB), and both signals are rejected at 0 dB.
* **SNR estimation (E-03; limitation).** On the paused signal the
  estimate tracks the injected SNR within about 1.3 dB, and `Noisy` is
  flagged from 15 dB down. **On a continuous signal with no pauses, the
  quality assessment cannot estimate SNR and never flags noise**, even at
  5 dB. The estimate relies on inactive frames.
* **Clipping (E-04; limitation).** Full-scale saturation is flagged
  (`Clipping`, `Marginal`) in every saturated case tested; the lowest
  had 7.5 % clipped samples. The detector's own threshold
  (`CLIPPING_RATIO`) is 0.1 % of samples at full scale. **Hard
  limiting below full scale (at 0.5 or 0.1) is not detected**: the
  detector counts samples at full scale only. Pitch is unaffected in all
  cases.
* **Voiced share (E-05).** Frame-level voiced share is within 0.011 of
  the known tone share. The reported `pitch.voiced_ratio` is relative to
  *active* frames, not the whole clip, and is unavailable when speech is
  insufficient (1/8 tone, 0.5 s).
* **Rejection (E-06).** Digital silence, white noise, pink noise and a
  150 ms burst are all rejected (`Unusable`), with no pitch reported.
* **Representation (E-07, E-08).** Three analyses of the same input give
  bit-identical values and equal fingerprints. Each of 7 malformed copies
  fails validation: dims, NaN, ±∞, non-unit length, version, schema.
  `validate` is a structural check: a well-formed but altered vector
  passes it. No tamper detection is claimed (D7).
  `ce.voice.stats` **refuses 8 kHz input by design** (`STATS_MIN_RATE` =
  16 kHz). The code is `voice.representation_invalid`.
* **Compatibility (E-09, E-12).** The matrix varies the sample rate
  only. The other compatibility dimensions (kind, version, schema, dims,
  normalization and source format) are covered by
  `tests/compatibility.rs`. Same-rate pairs are compared;
  16↔48 kHz pairs are refused (`SampleRateMismatch`) and never scored.
* **Similarity (E-11, E-13).** On four synthetic generators (4 seeds
  each), every within-generator score (min 0.9972) exceeds every
  between-generator score (max 0.9432). All 120 scores are
  `calibrated: false`.
  * This separation is a property of these generator settings. It says
    nothing about separating people.
  * The comparator offers no threshold and must not be used as one.
* **Lifecycle (E-14).** All 11 scenarios match the Phase 8.4 contract.
  They cover:
  * the enrollment happy path;
  * a missing scope, a revoked grant, an expired grant, withdrawn
    consent and a cross-subject grant (all denied with the right reason);
  * a request and context mismatch (`input_invalid`);
  * silence rejected, then enrollment `Failed`;
  * cancellation;
  * deletion and anchor-grant revocation (erasure `Completed`, then
    `profile_unavailable`).
* **Creation (§15).** Not evaluated: no creator exists. D6 planned a
  scripted creator, but the owner's 8.6 re-scope replaced it, so only
  creation contracts exist.

## Limitations

* Synthetic signals only. Real speech, real noise, reverberation,
  codecs, microphones, languages and speakers are untested.
* No biometric, identification, verification or fairness evaluation was
  done, and none would be meaningful with this representation.
* The snapshot is tied to x86_64 Linux floating-point behaviour. Other
  platforms are compile-checked only.
* Cost figures come from one cloud host.
