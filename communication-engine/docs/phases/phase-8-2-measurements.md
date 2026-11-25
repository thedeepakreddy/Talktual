# Phase 8.2 measurements — DSP voice analysis (synthetic signals only)

Date: 2026-11-25. Code: `ce-voice` on branch `claude/youthful-cannon-l2se16`
(local).

Reproduce:
`cargo run --release -p ce-voice --example voice_bench`.

Host: Linux x86_64 cloud container, Intel Xeon @ 2.30 GHz, 4 vCPU,
16 GB. Single thread, release build. No GPU, no audio device.

**Read this first.**
* Every number below comes from **synthetic** signals from
  `ce_voice::synth`: harmonic tones at a set f0 through two resonators,
  with a syllable envelope and pauses.
* They are not speech and not anyone's voice. No human speech, recording
  or dataset was used.
* Nothing here is evidence of accuracy on real voices, of speaker
  identity, or of biometric performance.
* The cosine matrix shows **acoustic** similarity between synthetic
  generator settings. It is uncalibrated and is not identity evidence.

## What was measured

* **Pitch error:** median YIN f0 of voiced frames against the generator's
  f0, over 3 s clips.
* **Pipeline time:** wall-clock time of `AnalysisPipeline::run`, covering:
  * validation and mono mix;
  * frame features;
  * quality assessment;
  * the 11 characteristics;
  * the `acoustic_statistics` representation.

  Each value is the median of 7 runs.
* **Peak RSS** of the benchmark process (`VmHWM`), covering everything it
  ran.
* **Cosine similarity** between representations of different synthetic
  settings.

## Output

## Pitch error (3 s clips, median f0 of voiced frames)

| rate | f0 Hz | measured Hz | error % |
|---|---|---|---|
| 8000 | 80 | 80.02 | 0.031 |
| 8000 | 110 | 110.02 | 0.014 |
| 8000 | 160 | 160.04 | 0.028 |
| 8000 | 230 | 230.08 | 0.033 |
| 8000 | 330 | 330.29 | 0.088 |
| 8000 | 480 | 480.42 | 0.087 |
| 16000 | 80 | 80.02 | 0.019 |
| 16000 | 110 | 110.01 | 0.013 |
| 16000 | 160 | 160.02 | 0.010 |
| 16000 | 230 | 230.02 | 0.007 |
| 16000 | 330 | 330.03 | 0.008 |
| 16000 | 480 | 480.17 | 0.035 |
| 48000 | 80 | 80.01 | 0.013 |
| 48000 | 110 | 110.01 | 0.012 |
| 48000 | 160 | 160.01 | 0.005 |
| 48000 | 230 | 230.01 | 0.003 |
| 48000 | 330 | 330.01 | 0.002 |
| 48000 | 480 | 480.03 | 0.006 |

## Pipeline time (features + quality + 11 characteristics + representation), median of 7

| rate | clip s | median ms | min ms | max ms | ms per audio s |
|---|---|---|---|---|---|
| 16000 | 1 | 4.92 | 4.89 | 4.97 | 4.92 |
| 16000 | 5 | 24.91 | 24.79 | 25.29 | 4.98 |
| 16000 | 30 | 150.31 | 149.61 | 150.74 | 5.01 |
| 48000 | 1 | 21.99 | 21.77 | 22.13 | 21.99 |
| 48000 | 5 | 114.76 | 114.19 | 115.56 | 22.95 |
| 48000 | 30 | 697.59 | 687.60 | 782.59 | 23.25 |

peak RSS of this process: 22868 KiB

## Cosine similarity of `acoustic_statistics` between synthetic settings (not identity)

| | A f0 140 | A' f0 140 seed 7 jitter 1% | B f0 200 | C f0 140 bright | D f0 260 bright F1 900 |
|---|---|---|---|---|---|
| A f0 140 | 1.0000 | 0.9892 | 0.8878 | 0.8978 | 0.1799 |
| A' f0 140 seed 7 jitter 1% | 0.9892 | 1.0000 | 0.8661 | 0.8580 | 0.1493 |
| B f0 200 | 0.8878 | 0.8661 | 1.0000 | 0.7655 | 0.2967 |
| C f0 140 bright | 0.8978 | 0.8580 | 0.7655 | 1.0000 | 0.2323 |
| D f0 260 bright F1 900 | 0.1799 | 0.1493 | 0.2967 | 0.2323 | 1.0000 |

## Interpretation, within the stated limits

* **Pitch.** At most 0.09 % error on these clean harmonic tones from 80 to
  480 Hz at 8, 16 and 48 kHz. With added noise (tests):
  * uniform noise of peak 0.1 (≈ 12 dB below the signal) keeps the error
    under 2 %;
  * that noise is flagged as `noisy`.

  Real speech is quasi-periodic and has octave errors, creak and breath.
  Performance on it is **unmeasured**.
* **Cost.** Linear in clip length: about 5 ms per audio second at
  16 kHz and about 23 ms at 48 kHz (frames are 4 times longer). The
  longest accepted clip (30 s) takes about 150 ms at 16 kHz and about
  0.7 s at 48 kHz. That is well inside the default 5 s job deadline. The
  runtime job service that would enforce the deadline is Phase 8.7.
* **Memory.** Frame features are about 40 bytes per 10 ms hop. The
  long-term spectrum is one vector. Per-frame spectra are not retained,
  because extraction runs in two passes.
* **Similarity.**
  * The same settings with different jitter and seed: 0.989.
  * A changed f0 or spectral tilt: 0.77–0.90.
  * Changed f0, tilt and resonance: 0.15–0.30.

  The representation responds to the acoustic parameters it summarizes.
  That is all these numbers show.

## Phase 8.3 addendum (2026-11-25)

Re-run of `voice_bench` after the Phase 8.3 changes. The similarity matrix
is identical to the 8.2 run above: naming the extraction parameters as
constants changed no values.

The new section measures how the **input sample rate** changes
`acoustic_statistics` for the same synthetic signal. The extraction
fingerprint does not cover the sample rate (it is an input condition, not
a setting), so such representations are currently *compatible*.

(extraction fingerprint of every representation above: 7e44a3beca5067a1)

## Cross-sample-rate check (Phase 8.3 open question, synthetic)

| setting | cosine 16 kHz vs 48 kHz | cosine 16 kHz vs 22.05 kHz |
|---|---|---|
| A f0 140 | 0.9801 | 0.9974 |
| A' f0 140 seed 7 jitter 1% | 0.9817 | 0.9981 |
| B f0 200 | 0.9818 | 0.9868 |
| C f0 140 bright | 0.9383 | 0.9970 |
| D f0 260 bright F1 900 | 0.9409 | 0.9791 |

**Reading.** The same synthetic signal at 16 and 48 kHz scores 0.94–0.98.
That is in the range of small acoustic changes in the matrix above (0.90
for a brighter spectrum, 0.99 for jitter). The sample rate therefore
**materially** changes the representation: the frame length, spectral
resolution and band coverage all differ. Whether to make the sample rate
(or a rate class) part of compatibility is an **open decision** for the
user (see `phase-8-progress.md`, Phase 8.3). No change was made without
approval.

## Phase 8.5 note

The cross-sample-rate question above is now resolved: since Phase 8.5,
`ce.voice.cosine` refuses pairs whose sample rates differ
(`sample_rate_mismatch`). `voice_bench` keeps printing the raw cosines as
the evidence for that policy, unchanged from the table above, next to the
comparator's verdict. See `phase-8-5-report.md`.
