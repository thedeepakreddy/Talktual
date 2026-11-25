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
| 8.1 Domain and contract foundation | **done, verified** (evidence below) | this commit |
| 8.2 Voice analysis foundation | not started (awaiting the user's go-ahead) | — |
| 8.3–8.9 | not started | — |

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
