# Voice representation comparison contract

Consolidated in Phase 8.6; the lifecycle operation was added in Phase 8.7
(§11). The implementation is the source of truth:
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
    // Phase 8.7: the metadata-only decision `compare` makes first.
    fn decide(&self, a: &RepresentationMeta, b: &RepresentationMeta, max_dims: u32)
        -> Result<Compatibility, CeError>;
    fn compare(&self, a: &VoiceRepresentation, b: &VoiceRepresentation, max_dims: u32)
        -> Result<ComparisonOutcome, CeError>;
}
```

* **Two representations, borrowed from the caller.** No profile id, store,
  handle, query or collection is accepted. Since Phase 8.7 the lifecycle
  also offers `compare_with_profile` (§11): one stored profile
  representation against one caller-held representation. Representations
  otherwise reach a caller only through `profile_representations`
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
* Lifecycle comparison exists only as one stored profile representation
  against one caller-held representation, same subject, one grant (§11).
  There is no profile-to-profile, cross-subject or multi-grant comparison.

## 11. Lifecycle comparison (Phase 8.7)

```rust
VoiceLifecycle::compare_with_profile(ctx: &RequestContext, profile: VoiceProfileId,
                                     probe: &VoiceRepresentation)
    -> Result<ComparisonOutcome, CeError>
```

### Authorization

The grant must carry **both `compare` and `extract_representation`**, for
the profile's subject. One call uses the grant once, and the use is
counted when authorization succeeds: a call that then fails (invalid
probe, unknown or unavailable profile, inactive profile, refusal) has
still used it, as for every other 8.4 read. Session consent, purpose,
expiry and revocation apply as for every lifecycle operation.

**`compare` alone is never sufficient**, and `compare` is **not a
least-privilege capability**. Why:
* the probe is caller-held, so its values and metadata are whatever the
  caller supplies;
* the stored `ce.voice.stats` vector has unit length, so a precise score
  against a crafted probe reveals one coordinate of it;
* 32 crafted probes reconstruct the whole stored vector.

Comparison is therefore **extraction-equivalent** in information exposure.

### Order (under the lifecycle's commit lock)

1. Authorize both scopes.
2. **Metadata-only load**:
   * blocked profiles are refused;
   * the subject must match (otherwise `voice.profile_unavailable`, the
     same as an unknown id);
   * `VoiceProfile::validate`;
   * each stored representation's id, kind, dims, adapter and version
     against its summary;
   * each stored representation's **metadata fingerprint** against the
     summary's `meta_fingerprint`.

   A mismatch blocks the profile (`voice.integrity_mismatch`). No stored
   value is read in this step.
3. Retention and anchor-grant refresh. Erasure (retention ended, anchor
   revoked) is as in 8.4. A suspension (anchor expired or exhausted) is
   **applied in memory only and never written** on this path: the stored
   values have not been verified, so the record is not re-versioned,
   re-sealed or stored, and no `Profile` event is audited. The next full
   load verifies the values, then persists the suspension.

   *Correction (Phase 8.7 remediation F-1).* The Stage C text said this
   step was "unchanged from 8.4". That was inaccurate: in Stage C the
   refresh wrote the suspended record back without verifying its values,
   so a transient corruption could be persisted. Stage D found it; the
   remediation removed the write.
4. The profile must be `Active`.
5. Select the stored representation of the probe's kind. If there is none,
   the result is `Refused { kind_mismatch }`.
6. `Comparator::decide` on stored and probe **metadata**. Incompatible
   pairs return `Refused` **without reading stored values**.
7. Stored-value integrity: full fingerprints and value validity. A failure
   blocks the profile.
8. `Comparator::compare(stored, probe, max_representation_dims)`.
9. Audit `ProfileCompared { profile }`.

### Integrity

`RepresentationSummary.meta_fingerprint` (Phase 8.7) is an FNV-1a
fingerprint of all representation metadata. The profile's content
fingerprint covers the summaries, so the stored descriptor is verified
before it is trusted.

The metadata fingerprint, like the existing fingerprints, hashes Rust's
`Debug` form of the metadata. That encoding is not guaranteed stable
across compiler versions. It is harmless while profiles live only in
memory; any future persistence must define a stable canonical encoding
first.

Like every fingerprint here, it **detects accidental corruption; it is not
tamper protection** and makes no cryptographic claim (decision D7).

### Comparator

The comparator is injected through `LifecycleDeps.comparator`: no metric
lives in the lifecycle. `decide` is exactly the metadata decision `compare`
makes first (cosine and scripted both call `decide_comparison`).

The comparator runs **while the commit lock is held**. It must not call
back into the lifecycle (that would deadlock) and must not panic (a panic
poisons the lock, after which every lifecycle call fails closed). Both
in-tree comparators are pure functions of their inputs.

### Concurrency

The whole operation, steps 1–9, runs under the one commit lock, so a
comparison is linearizable with every lifecycle mutation: it sees the
state entirely before or entirely after an update, suspension, erasure,
grant revocation or session end, never a mix and never a stale
authorization. An update's analysis runs outside the lock; comparisons
during it see the previous version. `lifecycle_compare_races.rs` forces
each of these interleavings deterministically (remediation F-2).

### Write behaviour

A comparison never writes to the profile store. It can only erase (retention
ended, anchor revoked) or block (failed integrity), both as in 8.4. No read,
comparison or sweep writes back a record whose stored values have not
passed the full integrity check (`lifecycle_compare_integrity.rs`).

### Result and audit

* **Result:** the comparator's own outcome, unchanged. Stored values and
  metadata are never returned. A refusal's reasons may reveal facts about
  the stored descriptor, which the required `extract_representation`
  scope already permits.
* **Audit:** `ProfileCompared` carries only the profile id: no score,
  outcome, reasons, metadata or values. Authorization denials are audited
  as before.
* **Probing is not prevented by auditing.** The bounded audit ring does
  not prevent probing campaigns: old records are dropped, and only a
  counter remains.

### Residual exposure

* There is **no comparison budget, rate limit or rounding** (deliberately
  deferred). Every permitted call returns a precise score.
* Grant use limits (`max_uses`) cap one grant only; hosts can issue
  others.
* The returned measurement is **not calibrated identity confidence**, and
  CE **makes no identity decision**: no threshold, ranking or
  authentication.
* Even so, a host can use a stored-profile-vs-probe comparison as a **1:1
  verification primitive**. That use, and its consequences, lie outside
  CE's contract and are the host's responsibility.
