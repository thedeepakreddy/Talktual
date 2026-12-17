# Phase 8.8 voice evaluation tables (synthetic signals only)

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
