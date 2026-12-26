# Voice intelligence (Phase 8): architecture, contracts and threat model

This document describes what Phase 8 **actually implements**, as of
Phase 8.8. The design intent is in `docs/phases/phase-8-plan.md`, and
where the two differ, the difference is stated here. The comparison
contract is detailed in [voice-comparison.md](voice-comparison.md).
Evaluation results are in `docs/phases/phase-8-evaluation.md`.

**In one paragraph.** `ce-voice` is a **library crate**. It does
model-free DSP voice analysis, a 32-value acoustic statistics
representation (`ce.voice.stats`, **not** an identity embedding) and
uncalibrated cosine similarity (`ce.voice.cosine`). It also provides
`VoiceLifecycle`: default-deny, grant-scoped enrollment, in-memory
profiles, same-subject comparison, erasure and a bounded audit log.
* Nothing is persisted, logged or sent anywhere.
* There is no model, no identification, no verification, no voice
  creation and no runtime or facade integration.
* All evidence is synthetic.

## 1. Crates and boundaries

| Unit | Contents |
|---|---|
| `ce-core::voice` | contracts only: ids, settings and limits, analysis, characteristic registry, representations, compatibility, similarity outcome, profiles, enrollment, grants, scopes, decisions, erasure, events, creation and adaptation contracts, capabilities, error codes |
| `ce-voice` | `analyzer` (`ce.voice.dsp`), `features`, `clip`, `quality`, `characterization`, `representation` (`ce.voice.stats`), `similarity` (`ce.voice.cosine`), `pipeline`, `scripted` (test adapters labelled scripted), `synth` (synthetic signals), `eval` (Phase 8.8 evaluation), `lifecycle` (policy, grants, enrollment, profiles, erasure, audit, in-memory stores) |

**Dependencies.** `ce-voice` depends on `ce-core` and `ce-audio-intel`
only. No third-party crate was added in Phase 8.

**Integration boundary.** The facade crate `communication-engine` does
**not** depend on `ce-voice`:
* there is no `voice_*` facade method, no runtime `VoiceState` and no job
  service;
* there is no `EventPayload` voice variant;
* events stay in the lifecycle's own bounded audit log.

A host that wants Phase 8 links `ce-voice` directly. That is an exception
to the rule "hosts depend on `communication-engine` only"
(`ARCHITECTURE.md`). It stays that way until runtime integration (D5) is
scheduled and built.

## 2. Analysis, representation and similarity (library calls)

* **Pipeline** (`AnalysisPipeline::run`), in this order:
  1. input validation (format, length, finite samples);
  2. features (framing, YIN pitch, spectra, activity gate);
  3. input quality (speech duration, SNR estimate, clipping, low sample
     rate);
  4. analyzer;
  5. output validation;
  6. requested representations;
  7. diagnostics: counts and timings only.

  It supports cancellation and deadlines through `Budget`; a truncated
  clip never yields a result.
* **Characteristics**: a closed registry of 11 descriptive measurements
  (pitch, energy, spectrum, HNR, an energy-peak rate proxy). Demographic,
  health, emotion and personality namespaces are prohibited.
* **`ce.voice.stats`**: 24 log-spaced long-term-average-spectrum bands
  (100–7600 Hz) plus pitch and energy statistics, unit-normalized. It
  needs at least 16 kHz (`STATS_MIN_RATE`) and enough voiced and active
  frames; otherwise it is refused, never zero-filled.
* **`ce.voice.cosine`**: `Comparator::decide` checks metadata first. Kind,
  rate, layout, extractor and version must match exactly. An incompatible
  pair is a typed refusal and never gets a score. The score is
  `SimilarityScore { calibrated: false, semantics: UncalibratedMeasure }`.
  It is not a probability and not identity evidence.

**Authorization of these library calls.** The pipeline, representer and
comparator decide **no** policy. Their earlier documentation said "the
runtime enforces it before and after a job": that runtime does not exist
(D5 deferred). Until it does, a host that calls them directly must
enforce consent itself. Only the `VoiceLifecycle` operations enforce
grants and session consent (§3). This is residual risk VR-03 in §6.

## 3. Lifecycle (`VoiceLifecycle`)

**Concurrency.** One commit lock (`Mutex<State>`) serializes every
decision and write. Audio analysis during enrollment and update runs
**outside** the lock, and the result is committed under it with a
version check.

**Two consent layers, both required at every grant-scoped operation.**
Host-level calls are different: `issue_grant` needs session consent only,
while `revoke_grant`, `grant_status`, `erase_subject_data`,
`end_session`, `sweep`, `status` and `audit_records` need neither:
1. the session's `voice_profile` consent (`ConsentSource`, supplied by
   the host);
2. a `VoiceGrant` bound to subject, session, purpose, scopes, expiry and
   an optional use limit.

The host **asserts** consent; CE **enforces** what is asserted.

**Served scopes** (default deny for the rest, `DenyReason::Restricted`):
* `enroll`;
* `read_profile`;
* `extract_representation`;
* `modify_profile`;
* `delete`;
* `compare`.

`analyze`, `characterize`, `verify_consistency`, `create`, `adapt` and
`revoke` are not served by the lifecycle. Grant revocation is a host-level
call (`revoke_grant`).

**Operations:**

| Operation | Scope(s) | Notes |
|---|---|---|
| `issue_grant` | — | requires session consent; bounded |
| `begin_enrollment` / `add_sample` / `finish_enrollment` / `cancel_enrollment` | `enroll` | the request must match the caller's context; samples are quality-checked; bounded counts and TTL |
| `profile`, `list_profiles` | `read_profile` | subject-scoped; listing bounded; metadata only |
| `profile_representations` | `read_profile` **and** `extract_representation` | returns stored values |
| `update_profile` | `modify_profile` **and** `enroll` | versioned; full integrity check before any write |
| `suspend_profile`, `reactivate_profile` | `modify_profile` | full integrity check before any write |
| `delete_profile` | `delete` | the erasure workflow; tombstone kept for audit (bounded) |
| `compare_with_profile` | `compare` **and** `extract_representation` | same subject only; see [voice-comparison.md](voice-comparison.md) §11 |
| `revoke_grant` | host | erases the profiles it anchors |
| `erase` | `delete` | erasure by profile |
| `erase_subject_data`, `end_session` | host | erasure by subject or session |
| `sweep` | host | consent-withdrawal poll (VR-08), retention expiry, anchor-grant suspension, enrollment expiry, grant clean-up |

**Profile states.**
* `Active` ⇄ `Suspended`: suspension happens when the anchor grant has
  expired or is exhausted; reactivation needs a new grant.
* An erasure ends in `Revoked`, `Expired` or `Deleted`.

**Integrity (D7: FNV-1a 64, not cryptographic).** Every profile carries
fingerprints of its summaries and of each representation's metadata and
values.
* A full load checks metadata and values.
* The comparison path checks metadata first and values only for
  compatible pairs.
* **No record is ever written back without full verification**,
  including the suspension write-back in `refresh` (8.7 finding F-1).
* A mismatch blocks the profile (`voice.integrity_mismatch`), and only
  erasure can then remove it.

FNV detects accidental corruption. It gives **no** protection against
deliberate tampering by anyone who can write the store.

**Audit.** A bounded ring of operational records (`audit_capacity`,
default 1 024). Records carry ids, scopes, outcomes and reason codes,
never samples, values, scores or characteristic values. Tested by
`lifecycle_privacy_resources` and `lifecycle_compare`.

**Bounds** (`LifecycleLimits` defaults):

| Limit | Default |
|---|---|
| audit records | 1 024 |
| tombstones | 256 |
| finished enrollments | 64 |
| pending updates | 8 |
| profiles per subject | 4 |
| list page | 64 |
| store retries | 2 |

`VoiceSettings.resources` also bounds grants, profiles, enrollments,
samples and representation dimensions. Its job, queue and deadline fields
are validated but **not enforced**: no job service exists (D5).

## 4. Threat model, checked against code (plan §12)

| Threat (plan §12) | Implemented mitigation | Evidence | Residual |
|---|---|---|---|
| Unauthorized cloning | no creator exists (D6; the scripted creator was never built after the 8.6 re-scope); `create` is not a served scope | `SERVED_SCOPES`; `declared_capabilities_are_honest` | creation contracts exist without an implementation |
| Profile theft / representation leakage | in-memory only; values returned only with `extract_representation`; audit and diagnostics carry no values | `lifecycle_privacy_resources`, `lifecycle_compare` audit tests | memory of the host process; anything the host does with returned values |
| Unauthorized comparison / surveillance | lifecycle comparison is same-subject, named profile only, and needs both scopes; no 1:N, search or identification API | `lifecycle_compare` | **crafted probes reconstruct the stored vector (32 queries)**, so comparison is extraction-equivalent; a host can use the score as a **1:1 verification primitive** (owner-acknowledged, VR-01, VR-02) |
| Profile reuse after revocation | revocation erases the profiles the grant anchors, under the commit lock; linearized with comparison | `lifecycle_policy`, `lifecycle_erasure` (erasure on revocation); `f2_revocation_…` (linearization with comparison) | revocation's **single critical section** is verified by code review only: no test detects a lock release between the grant write and erasure (8.7 R-1, mutation M4; H-05). No job service, so "cancel queued jobs" does not apply yet. Session-consent withdrawal revokes the session's grants and erases what they anchor (VR-08; `lifecycle_consent_withdrawal`). |
| Consent misuse (analyze → clone) | operation-scoped grants in the lifecycle | `lifecycle_policy` (scope independence) | **direct library calls are not policy-checked** (VR-03) |
| Revocation bypass | ids are not capabilities; every lifecycle operation re-authorizes | `lifecycle_policy` | — |
| Provider data leakage | no remote adapter; capabilities declare in-process and offline | `declared_capabilities_are_honest` | future providers need approval |
| Malicious inputs | bounded clip length, finite samples, rate and channel limits, output validation, representation validation (dims, finiteness, unit norm, version) | `analysis`, `integrity`, `compatibility`, `comparison_contract`; evaluation E-06, E-08 | — |
| Store corruption | fingerprints, block on mismatch, verify before write (F-1) | `integrity`, `lifecycle_compare` `f1_*` | FNV is not tamper-proof (VR-04) |
| Resource exhaustion | bounded stores, lists, audit, tombstones, enrollments, pending updates; typed capacity refusals | `lifecycle_privacy_resources` | job queue and concurrency limits unenforced (D5) |
| Adapter compromise | contract validation of analyzer and representer outputs; `forbid(unsafe_code)`; no native code | `analysis`, pipeline output validation | — |
| Supply chain | no new dependency in Phase 8; `cargo deny` gate | `scripts/verify.sh` | advisories can appear later (as in 8.7) |
| Sensitive inference | prohibited characteristic namespaces; closed registry | `ce-core` voice contract tests | — |

## 5. Verification commands

```sh
cd communication-engine
scripts/verify.sh                                        # all gates (includes cargo deny)
cargo test --release -p ce-voice                         # voice suites, including the pinned evaluation
cargo run --release -p ce-voice --example evaluate_voice # Phase 8.8 evaluation tables
cargo +1.85.0 test --workspace --all-targets             # MSRV
```

Cross targets (iOS, Android, Windows MSVC, macOS, wasm32) are
**compile-only** checks in `verify.sh`.

## 6. Residual risks (owner-acknowledged or deferred)

| ID | Risk | Status |
|---|---|---|
| VR-01 | comparison against caller-held probes reconstructs the stored vector (32 crafted queries); comparison is extraction-equivalent | accepted (8.7 owner decision: both scopes required; no budgets) |
| VR-02 | a host can use same-subject comparison as a 1:1 verification primitive, although the score is uncalibrated | accepted (8.7 owner decision) |
| VR-03 | analysis, representation and comparator library calls enforce no grant; only the lifecycle does | open until runtime integration (D5) |
| VR-04 | FNV fingerprints detect corruption, not tampering | accepted (D7) |
| VR-05 | no job service: no queue bounds, deadlines, supervision or abandonment for voice work; the host's thread does the work | deferred (D5) |
| VR-06 | synthetic evidence only; no claim about real speech, speakers or biometric performance | standing limitation |
| VR-07 | input quality flags clipping only at full scale, and estimates SNR only when the clip has pauses | measured limitation (evaluation E-03, E-04) |
| VR-08 | consent withdrawal (plan §11; audit A-1). **Resolved by owner decision B.** A withdrawal (`ConsentState::Revoked`) revokes the session's live grants and erases what they anchor. It takes effect at the next lifecycle call after any operation sees it, and at every `sweep`, which polls the consent of each session holding a live grant. Until then, access is already denied. `Denied`, `Unknown` and consent-source errors deny without erasing. Edge cases (8.9 re-check): an erasure that does not complete leaves the profile blocked, and the host retries it with `revoke_grant` or `erase` (C-3). A profile re-anchored by reactivation under another session's grant is erased only when that grant's session withdraws, or by `end_session` of its own session (C-5). The call that observes the withdrawal is denied, and the erasure runs at the next call, which may then report `already_revoked` or 0 erased (C-4, C-7). | closed (`lifecycle_consent_withdrawal.rs`) |
| VR-09 | when a use-limited grant also anchors the profile, its last permitted use is counted, then denied (`ProfileNotActive`), and the profile is suspended (audit A-2) | recorded; undocumented before 8.9 |
