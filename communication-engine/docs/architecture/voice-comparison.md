# Voice representation comparison contract

Consolidated in Phase 8.6. The implementation is the source of truth:
* `crates/ce-core/src/voice/{similarity,representation}.rs` (contracts);
* `crates/ce-voice/src/similarity.rs` (`ce.voice.cosine`);
* `crates/ce-voice/src/scripted.rs` (the scripted test comparator).

## 1. Purpose and scope

The operation computes one **uncalibrated mathematical measurement**
between exactly two voice representations the caller already holds. It
says how similar two vectors are under a named method. It says nothing
about who produced the audio.

**What this operation does not do:**
* speaker identification;
* identity verification or authentication;
* discovery, search, candidate retrieval or one-to-many comparison;
* ranking, matching or indexing;
* thresholds or accept/reject decisions;
* calibration, or probabilities or confidences of any kind;
* biometric accuracy evaluation.

None of these exists anywhere in CE.

## 2. Input model

```rust
pub trait Comparator: Send + Sync {
    fn capabilities(&self) -> VoiceCapabilities;
    fn compare(&self, a: &VoiceRepresentation, b: &VoiceRepresentation, max_dims: u32)
        -> Result<ComparisonOutcome, CeError>;
}
```

* **Two representations, borrowed from the caller.** No profile id, store,
  handle, query or collection is accepted. The lifecycle offers no
  comparison operation: the Phase 8.4 policy denies the `compare` scope.
  Representations reach a caller only through `profile_representations`
  (`read_profile` + `extract_representation`), or from its own pipeline
  run.
* `max_dims` is the caller's dimension limit
  (`VoiceResourceLimits::max_representation_dims`, at most 65 536).
* **Authorization is the caller's job.** Compatibility is not
  authorization.

**Implementations:**

| Comparator | Kind | Method | Recognizes |
|---|---|---|---|
| `ce.voice.cosine` 1.0.0 | real (DSP), deterministic | `cosine` | `ce.voice.stats` 1.0.0: `acoustic_statistics`, 32 dims, L2, current extraction fingerprint, ≥ 16 kHz |
| `ce.voice.scripted-comparator` 1.0.0 | **scripted test double**: the score is supplied by the test | `scripted` | only the scripted representer (any dims) |

## 3. Decision and validation order

The order is fixed. Every step before 4 reads metadata only:

1. **Descriptors** (`RepresentationMeta::check_descriptor`, both sides).
   A failure is an error naming a typed `DescriptorFault`:
   * schema (`voice.unsupported_version`);
   * data class;
   * extraction fingerprint;
   * `1 ≤ dims ≤ max_dims`;
   * source format present and valid;
   * provenance.
2. **Pairwise compatibility** (`compatibility`). On any difference the
   pair is `Refused { Incompatible { reasons } }`, with every reason
   sorted. The compared fields are:
   * schema;
   * kind (comparable kinds only);
   * extractor id, version and implementation kind;
   * dims and normalization;
   * extraction fingerprint;
   * sample rate;
   * source channel layout.
3. **Recognition** (`ExtractorSpec`). An extractor the comparator does not
   know gives `Refused { [unrecognized_extractor] }`.
4. **Values** (`VoiceRepresentation::validate`). Any of these is an error
   with `voice.representation_invalid`:
   * the value count differs from `dims`;
   * a value is not finite (NaN, +∞, −∞);
   * an L2 representation is not of unit norm (tolerance 1e-3).
5. **Computation**, then **output validation** (`ComparisonOutcome::validate`).

Steps 1–3 are `ce_core::voice::decide_comparison`, shared by both
comparators. A refused pair's values are never read, so a NaN or ∞ in a
refused pair cannot change the outcome.

## 4. Compatibility restrictions (Phase 8.5, unchanged)

* **Sample rate:** exactly equal. There is no resampling, no tolerance and
  no rate classes.
* **Channel layout:** the source layout must be exactly equal (`mono`,
  `stereo`, `discrete(3..=8)`). Input is mixed to mono by the mean
  *during extraction*. That rule is pinned in the extraction fingerprint
  and never applied between representations.
* **Descriptor, extractor and version:** an exact match against the
  comparator's recognized list. Metadata is never inferred, and a missing
  source format is never defaulted.
* **No conversions of any kind exist.**

## 5. Metric

`ce.voice.cosine` computes `cos(a, b) = Σ aᵢbᵢ / (‖a‖·‖b‖)`:
* accumulated in f64 over f32 inputs;
* returned as f32, clamped to [−1, 1].

* **The clamp** only removes rounding drift. For valid inputs the
  Cauchy-Schwarz inequality bounds the exact value to [−1, 1]. Inputs are
  never clamped or rescaled.
* **The helper `cosine(a, b)`** returns `None` instead of a number when:
  * the lengths differ, or the inputs are empty;
  * either norm is zero;
  * the denominator or dot product is not finite.

  The comparator maps `None` to `voice.representation_invalid`. No value is
  fabricated.
* **Range and overflow.** f64 accumulation of f32 inputs cannot overflow:
  `f32::MAX² × 65 536 ≈ 7.6·10⁸¹` is far below `f64::MAX`. Subnormal f32
  inputs stay representable. In practice the comparator receives only
  unit-norm vectors, because L2 is required for recognition and checked in
  step 4.
* **Properties.** It is deterministic and symmetric (bit for bit, as
  tested). It equals 1 for identical vectors and −1 for opposite ones.
* **Cost.** O(dims) time and O(1) extra memory, bounded by `max_dims`.
  There is no cancellation input, because the work is bounded, pure and
  short.

## 6. Output

```rust
ComparisonOutcome::Compared {
    kind: SimilarityKind,          // e.g. Acoustic for acoustic_statistics
    score: SimilarityScore {
        value: f32,                // cosine: [−1, 1]
        semantics: SimilaritySemantics::UncalibratedMeasure,
        calibrated: false,
    },
    method: String,                // "cosine" (or "scripted")
    limitations: Vec<ComparisonLimitation>,
    provenance: VoiceProvenance,   // comparator id and version: the metric/version identity
}
ComparisonOutcome::Refused { compatibility: Compatibility::Incompatible { reasons } }
```

* **`SimilaritySemantics`** (Phase 8.6) has one variant,
  `uncalibrated_measure`. It replaced the detector-score
  `ScoreSemantics::HeuristicConfidence`, which described a confidence in
  [0, 1]. No variant can express calibration, probability or confidence,
  and old labels do not deserialize. A score with `calibrated: true` fails
  validation.
* **Limitations** always include `uncalibrated` and
  `not_identity_verification`. Cosine adds `condition_sensitive`, and
  `short_input` when either side had less than 3 s of speech.
* **What the score is not.** It is not an identity probability or
  confidence, an authentication or verification result, or a decision
  about a person. Higher means the two vectors point in more similar
  directions; recording conditions influence it.

## 7. Errors and refusals

| Situation | Result |
|---|---|
| Malformed or missing descriptor | `Err`, code from the fault (`voice.representation_invalid`, `voice.unsupported_version` or `voice.input_invalid`), context `fault` |
| Incompatible or unrecognized pair | `Ok(Refused { reasons })`: no score, no value read |
| Non-finite or degenerate values, wrong value count, non-unit L2 | `Err(voice.representation_invalid)` |
| Unsupported kind for the comparator | `Err(voice.unsupported)`. Defensive only: a recognized extractor already fixes the kind, so this is unreachable after step 3. |
| Scripted comparator set to fail | `Err(voice.scripted_failure)` |

## 8. Privacy and diagnostics

* Comparators log nothing and emit no events.
* Errors and refusals carry codes, reason names and fault names only.
* No values, rates, ids or subject references appear in them.
* Representation values are biometric (`DataClass::Biometric`).

## 9. Evaluation boundaries

* **Synthetic only.** All evidence comes from:
  * synthetic voice-like signals (`ce_voice::synth`, not speech);
  * seeded pseudo-random vectors.

  The tests are listed in `docs/phases/phase-8-6-report.md`.
* **What the evidence shows.** It establishes contract behaviour and
  numerical properties under the tested conditions. It is **not**
  evidence of speaker identification or verification performance, error
  rates, real-world robustness or compliance.

## 10. Limitations

* One real metric (cosine) and one real representation kind exist.
* Recognition lists are hard-coded to the extractors that exist; new
  versions need an explicit update.
* The descriptor does not capture recording conditions.
* No lifecycle comparison operation (an open owner decision since 8.5).
