# Phase 8.0 — Voice Intelligence & Voice Creation: reconnaissance and engineering plan

* **Status: PLAN. No implementation has started.** Approval is requested
  for the decisions in §21 before Phase 8.1 begins.
* **Date**: 2026-11-25.
* **Source**: *CE Phase 8 Voice Intelligence Architecture* directive (PDF,
  authoritative).

## 1. Repository reconnaissance

| Item | Finding |
|---|---|
| Location | `/home/user/Talktual` (Talktual app + `communication-engine/` CE workspace) |
| Remote `main` | `12456ab` "Merge pull request #13" (Phase 7 merge) — matches the directive |
| Working tree | clean; the local checkout was 13 commits behind `origin/main` (stale, no local changes) and was fast-forwarded by branching from `origin/main` |
| Branch for Phase 8 | `claude/youthful-cannon-l2se16`, created from `12456ab` (see decision D1) |
| Phase 7 state | CLOSED, ACCEPT WITH LIMITATIONS (`phase-7-closure.md`); handoff says Phase 8 has not started |
| Baseline tests (re-run, not assumed) | `cargo test --workspace --all-targets` on `12456ab`: **412 passed, 0 failed** (Phase 7 closure reported 412) |
| Toolchain | stable 1.97 active, 1.85.0 installed; workspace MSRV **1.85**, edition 2024, resolver 3, `unsafe_code = "forbid"` |
| Workspace crates | `ce-core`, `ce-audio`, `ce-audio-intel`, `ce-speech`, `ce-semantic`, `ce-translate`, `ce-orchestrate`, `communication-engine`, `ce-testkit`; excluded adapters `ce-asr-sherpa`, `talktual-bridge` |
| Licensing policy | `deny.toml`: MIT, Apache-2.0, Unicode-3.0 only; anything else needs review |
| ADRs | 0001–0033 (latest: Phase 7 orchestration 0030–0033) |
| Gates | `scripts/verify.sh` (fmt, clippy `-D warnings`, tests default/all features, rustdoc `-D warnings`, smoke examples, Phase 3–7 evaluation gates, 5 cross targets, `cargo deny`); CI `gates` + `msrv` |
| Standing user rules (handoff) | commits/PRs end "Built by Deepak and Claude"; no session links or model names; push only to `deepak/gallant-hamilton-wegi2i`; no downloads, paid APIs, credentials, deployments, external transmission or destructive git without approval |

### What Phase 8 can reuse

| Existing piece | Where | Use in Phase 8 |
|---|---|---|
| `DataClass::Biometric` | `ce-core/src/privacy.rs` | class of audio, representations, profiles |
| `ConsentPurpose::VoiceProfile` (reserved, "CE implements no voice enrollment or cloning") | `ce-core/src/privacy.rs` | session-level gate; refined by operation-scoped grants (§11) |
| `ConsentState` (unknown/granted/denied/revoked), session consents, `update_consent` | `privacy.rs`, `session.rs`, facade | required precondition for every voice operation |
| `RetentionPolicy` (ephemeral, session, bounded; no "forever") | `privacy.rs` | profile retention |
| `DataErasure` + `ErasureScope::{Session, Subject}` ("any voice-profile feature must implement it before it can be accepted") | `privacy.rs` | implemented by the profile store |
| Redaction policy on all observable output | `observability.rs`, runtime | logs never show biometric fields |
| "Voice governance (no implementation)" prerequisites | `docs/architecture/privacy.md` | the policy design must satisfy every listed prerequisite |
| `AudioBlock`, `AudioFrameMeta`, `analysis_tap` | `ce-core/src/audio`, `ce-audio` | analysis input; live-stream tap |
| DSP (`Fft`, `hann`, `power_db`), `QualityAnalyzer` (level, SNR, clipping, usability), conditions, VAD, `synth` | `ce-audio-intel` | built-in analyzer and enrollment quality; synthetic evaluation signals |
| Supervised worker pattern (thread, `catch_unwind`, heartbeat, abandon), bounded channels | Phases 3–6 workers | voice job worker |
| Abandoned-worker cap, worker generations, stale rejection | Phase 7 `runtime/core/pipeline.rs` | voice workers count against the same cap |
| `Reservoir` latency summaries, counters in status | `ce-speech`/`ce-semantic` metrics | voice counters |
| Capability-describe pattern (`*Capabilities`, factories, locality policy) | Phases 4–6 | voice adapter capabilities and policy |

### Constraints found

* No persistence exists anywhere in CE; Phase 8 must not introduce it by
  default (directive §5.2, §23).
* `ConsentPurpose::VoiceProfile` is one coarse purpose; the directive needs
  operation-specific consent (§15.2). The plan adds scoped grants rather
  than widening the Phase 1 enum (D4).
* Phase 7 pipelines are streaming stage graphs (`StageKind` = analysis,
  recognition, semantics, translation). Most voice operations are
  request/response jobs on a bounded audio clip, not streams. Adding a
  `StageKind` would modify a closed phase (D5).
* No Rust crate in the dependency set provides speaker embeddings or speech
  generation; anything model-based needs a download and native runtime
  (approval gate).

## 2. Baseline verification

Verified: remote `main` = `12456ab`; branch created from it; tree clean;
412/412 tests. Not re-run at plan time (will be run at 8.1 start and at
every commit): full `verify.sh`, MSRV, Talktual gates.

## 3. Existing architecture (relevant slice)

```text
host ─▶ communication-engine facade (Engine, EngineBuilder)
          │ commands (bounded) ─▶ runtime core actor (single owner)
          │                         ├─ audio state   (Phase 2: streams, consent gate, taps)
          │                         ├─ intel state   (Phase 3 analysis workers)
          │                         ├─ speech state  (Phase 4 recognition workers)
          │                         ├─ semantic st.  (Phase 5)
          │                         ├─ translation   (Phase 6)
          │                         └─ pipelines     (Phase 7: graph, epochs, generations, abandoned cap)
          ◀─ EventEnvelope { sequence, privacy: DataClass, session_id, payload } (broadcast)
contracts: ce-core (no logic)   logic: ce-audio, ce-audio-intel, ce-speech, ce-semantic, ce-translate, ce-orchestrate
```

## 4. Proposed Phase 8 architecture

```text
host ─▶ facade: voice_* API ─▶ runtime core: VoiceState (owner of all voice resources)
                                  ├─ PolicyEngine (pure): grant + session consent + profile status → Decision
                                  ├─ ProfileRegistry (in-memory, bounded, TTL; DataErasure)
                                  ├─ EnrollmentManager (state machines, bounded)
                                  ├─ VoiceJobPool: bounded queue + bounded concurrent supervised workers
                                  │     job kinds: analyze, characterize, extract, compare, consistency, create, adapt
                                  │     each job: deadline, cancellation token, generation, abandon on stall
                                  └─ adapter registry: analyzers, representers, comparators, creators (capabilities)
events: EventPayload::Voice(VoiceEvent) — Operational lifecycle; Biometric only where a host explicitly
        receives a representation (never in logs)
```

**Principles applied.**
* Policy is checked **in the runtime before a job is queued and again in
  the worker before execution** (revocation between queue and run is
  honoured).
* Representations never leave `VoiceState` except to an authorized
  caller with the `extract_representation` scope; events carry ids,
  dimensions and fingerprints only.
* Creation and adaptation produce **voice configurations and artifact
  references**, never playback (Phase 9).

## 5. Crate and module plan

| Unit | Contents | Why |
|---|---|---|
| `ce-core::voice` (new module) | ids, config, capabilities, domain types, grants/scopes, decisions, errors codes, events, status | contracts live in ce-core (Phases 3–7 convention); no logic |
| `crates/ce-voice` (new crate; deps: ce-core, ce-audio-intel for DSP/quality reuse) | `analysis/` (pipeline, input validation, built-in DSP analyzer), `characterize`, `representation/` (trait, built-in statistical representer, compatibility), `similarity` (comparator trait, cosine), `consistency`, `profile` (registry, store trait, in-memory store, integrity, erasure), `enroll` (state machine), `policy` (pure engine), `create` (creator trait, config validation), `adapt` (contracts only), `scripted` (fake/scripted adapters), `worker` (supervised job worker), `eval` | one crate, many modules: the pieces share types and DSP; separate crates per capability would duplicate plumbing (directive §3.2 "avoid unnecessary crates") |
| `communication-engine/src/runtime/core/voice.rs` | VoiceState, command handling, job admission, housekeeping, abandoned-cap accounting | same shape as Phases 3–6 |
| facade | `voice_*` methods, builder registration of adapters | |
| No new third-party dependency | — | DSP is in ce-audio-intel; integrity via FNV/structural checks (see D7 for SHA-256) |

## 6. Domain model

| Concept | Type | Notes |
|---|---|---|
| Voice subject | `SubjectRef` (opaque host string, reuse `ErasureScope::Subject`) | never a name or raw personal identifier |
| Voice profile | `VoiceProfile { id, version, subject, status, kind: Temporary/Session/Persistent(D3), created_at, expires_at, representations: Vec<RepresentationRef>, characterization: Option<CharacterizationId>, provenance, grant_id, integrity }` | not a recording, transcript, speaker label, device, model or provider |
| Representation | `VoiceRepresentation { meta: RepresentationMeta, values: BoundedVec<f32> }`; `RepresentationMeta { kind (semantic type), implementation, version, dims, normalization, extraction conditions, quality, data_class: Biometric }` | `kind` distinguishes `acoustic_statistics`, `identity_embedding`, `style`, `prosody`, `provider_opaque` |
| Characteristic | `Characteristic { id (registry key, e.g. `pitch.median_hz`), value: Measured/Estimated/Unavailable{reason}/Unsupported, unit, confidence (semantics declared), conditions, analyzer + version }` | extensible registry; subjective labels are a separate `DescriptiveLabel` type, none built in; **no** gender, age, ethnicity, health, emotion, personality |
| Analysis result | `VoiceAnalysis { id, input provenance, quality: InputQuality, status: Complete/Partial/Rejected, characteristics, diagnostics }` | |
| Comparison | `Comparison { a, b, compatibility, score: Option<Score{value, semantics, calibrated: false}>, limitations }` | similarity ≠ verification |
| Consistency | `ConsistencyReport { reference profile, samples, per-sample scores, summary, limitations }` | never "same person" |
| Creation | `CreationRequest { profile?, mode, config: VoiceConfig, policy ctx }` → `CreationResult { voice config, artifact ref?, provenance, quality? }` | no playback |
| Grant | `VoiceGrant { id, subject, scopes: BTreeSet<VoiceScope>, granted_by (opaque), granted_at, expires_at, revoked_at, purpose note (operational), max_uses? }` | operation-specific consent |
| Decision | `PolicyDecision::{Allow{grant}, Deny{reason}}` with `DenyReason` enum | audited (operational event) |

## 7. Contract inventory

**Reused:** `AudioBlock`/`AudioFrameMeta`, `DataClass`, `ConsentPurpose::VoiceProfile`, `ConsentState`, `RetentionPolicy`, `DataErasure`/`ErasureScope`/`ErasureReport`, `CeError`/`ErrorCategory`, `SessionId`, `MonotonicTime`/`WallTime`, `ScoreSemantics`, `Percentiles`, `EventEnvelope`, `RuntimeHealth`, `MetricsSnapshot`.

**New (ce-core::voice):**
`VoiceConfig`/`VoiceSettings` (validated, fingerprinted, bounded) ·
`VoiceProfileId`, `RepresentationId`, `AnalysisId`, `EnrollmentId`,
`VoiceGrantId`, `VoiceJobId` · `AnalysisRequest`, `AnalysisInput`
(blocks + provenance), `VoiceAnalysis`, `InputQuality`,
`Characteristic`, `CharacteristicValue`, `CharacteristicId` registry ·
`RepresentationMeta`, `RepresentationKind`, `VoiceRepresentation`,
`Compatibility` · `ComparisonRequest`, `Comparison` ·
`ConsistencyRequest`, `ConsistencyReport` · `EnrollmentRequest`,
`EnrollmentState`, `EnrollmentStatus` · `VoiceProfile`, `ProfileStatus`,
`ProfileKind`, `ProfileProvenance`, `ProfileIntegrity` ·
`VoiceScope`, `VoiceGrant`, `PolicyDecision`, `DenyReason` ·
`CreationMode`, `VoiceCreationConfig` (typed, bounded; controlled
`extensions: BTreeMap<namespaced key, bounded scalar>`),
`CreationRequest`, `CreationResult`, `ArtifactRef` · `AdaptationRequest`
(contract only) · `VoiceCapabilities` per adapter (analysis,
characterization, representation kinds, similarity, creation modes,
adaptation, languages, input/output formats, resources, streaming,
offline, locality, consent requirements) · `VoiceEvent`, `VoiceStatus`,
counters · commands/outcomes · `voice.*` error codes.

**Versioning:** `VOICE_SCHEMA_VERSION`; representations carry
implementation id + version; profiles carry schema version and are
rejected (`unsupported_version`) rather than silently migrated.

## 8. Processing flows

**Analysis (job).** validate request (size ≤ `max_clip_ms`, rate,
channels, finite samples) → policy (`analyze` scope + session
`voice_profile` consent) → quality assessment (reuse `QualityAnalyzer`
+ VAD: speech duration, SNR, clipping, silence) → eligibility (min speech
ms) → analyzer selection by capability → queue (bounded) → worker:
re-check policy → execute with deadline/cancel → validate output (finite,
ranges, declared characteristics only) → confidence → normalize → result
→ event (operational) → result held in bounded TTL cache, returned to the
caller.

**Enrollment.** create (grant with `enroll`) → `AwaitingInput` → add
samples (bounded count/duration) → `Validating` (quality per sample, total
speech) → `Processing` (characterize + extract representations per
supported kind) → `Completed` → profile created (`Active`) — or
`Failed{reason}` / `Cancelled` / `Expired` (TTL while awaiting input).

**Comparison.** policy (`compare`, both profiles' grants) → compatibility
check (kind, implementation, version, dims, normalization) → comparator
→ uncalibrated score + limitations; incompatible → typed refusal, never a
score.

**Creation.** policy (`create` scope, profile Active and creator allowed by
profile scope, mode allowed) → capability selection → config validation →
job → creator → `CreationResult` (configuration + optional artifact ref
held in bounded memory) → event.

## 9. Lifecycle state machines

```text
Enrollment: Created ─▶ AwaitingInput ─▶ Validating ─▶ Processing ─▶ Completed
               │            │  ▲  (samples)  │             │
               │            │  └─────────────┘(needs more) │
               ├────────────┴──── cancel ───────────────────┴─▶ Cancelled
               ├── grant revoked/expired at any step ─────────▶ Revoked / Expired
               └── validation or processing error ────────────▶ Failed{reason}
(“PendingAuthorization” dropped: authorization is checked at creation; a request without a valid grant is refused, not parked.)

Profile:   Active ─▶ Suspended(grant expired; recoverable by a new grant) ─▶ Active
             │ ─▶ Revoked (terminal; data erased) ─▶ (removed)
             │ ─▶ Expired (retention ended; data erased)
             └─▶ Deleted (explicit; data erased; tombstone id kept for audit, bounded)
Grant:     Active ─▶ Expired | Revoked (terminal)
Job:       Queued ─▶ Running ─▶ Succeeded | Failed | Cancelled | TimedOut | Abandoned
Adapter:   Registered ─▶ Ready ─▶ Failed (refuses jobs) ; health reported
```

Every transition is enforced in code and covered by tests (8.4/8.7).

## 10. Adapter architecture

Traits in `ce-voice`: `VoiceAnalyzer`, `Representer`, `Comparator`,
`VoiceCreator`, `VoiceAdapter` (common: `capabilities()`, `init()`,
`health()`, `shutdown()`), each created by a factory registered on the
builder. Locality and consent requirements are declared; remote/local
service adapters are refused unless policy allows (Phase 5/6 pattern).

**Implemented in Phase 8 (no download):**

| Adapter | Real or test | What it does |
|---|---|---|
| `ce.voice.dsp` analyzer | real, deterministic DSP | pitch (autocorrelation/YIN-style f0, voiced ratio, median, range, stability), energy and dynamics, spectral centroid, tilt and roll-off, harmonic-to-noise estimate, a speaking-rate **proxy** (energy-peak rate, labelled as a proxy), quality and conditions from ce-audio-intel |
| `ce.voice.stats` representer | real, deterministic | `acoustic_statistics` vector (e.g. long-term average spectrum bands + pitch/energy stats), normalized; **explicitly not an identity embedding** |
| `ce.voice.cosine` comparator | real | cosine on compatible vectors; uncalibrated |
| scripted analyzer / representer / comparator / creator | test only | success, failure, delay, timeout, cancel, invalid output, unsupported, resource exhaustion, policy-denied paths; labelled `scripted` in capabilities |

**Not implemented (approval):** identity embedding models, real voice
generation, adaptation/training, remote providers.

## 11. Consent and policy architecture

* **Two layers, both required:**
  1. the session's `ConsentPurpose::VoiceProfile` is `Granted` (Phase 1
     contract; `Capture` is also required for live streams);
  2. a `VoiceGrant` naming the subject, the **scopes** and an expiry.
* **Scopes**: `analyze`, `characterize`, `extract_representation`,
  `enroll`, `read_profile`, `compare`, `verify_consistency`, `create`,
  `adapt`, `modify_profile`, `revoke`, `delete`. They are independent:
  analyze ≠ enroll ≠ create; a creation grant has its own expiry and
  optional use limit (§9.3 of the directive).
* **The host asserts consent; CE enforces it.** CE cannot verify who
  consented. Grants are issued through an explicit facade call that
  records `granted_by` (opaque), time and scopes; possession of audio is
  never authorization.
* **Revocation** of a grant or of session consent: queued jobs for it are
  cancelled, running jobs' results are discarded, profiles under it move to
  Revoked and their biometric data is erased.
* **Audit**: every decision emits an operational `VoiceEvent::Decision`
  (ids, scope, outcome, reason); no biometric data.
* **Restricted by design**: no subject lookup by voice, no 1:N search, no
  background identification on live streams; comparisons are only between
  explicitly named, authorized items.

## 12. Privacy and threat model

| Threat | Mitigation | Residual |
|---|---|---|
| Unauthorized cloning | creation requires `create` scope on an Active profile + session consent; no real creator shipped | host can lie about consent (documented: CE enforces, host attests) |
| Profile theft / representation leakage | in-memory only; representations never in events/logs/health; returned only with `extract_representation`; redaction tests | memory dump of the host process |
| Unauthorized comparison / surveillance | comparisons only between named items with grants; no 1:N, no live identification | — |
| Profile reuse after revocation | revocation erases, cancels queued, discards running results; re-check at execution | race window = one in-flight job (its result is discarded) |
| Consent misuse (analyze → clone) | operation-specific scopes | — |
| Revocation bypass | ids are not capabilities; every op re-evaluates policy | — |
| Provider data leakage | no remote adapters; locality policy refuses them | future providers need approval |
| Malicious inputs (huge, NaN, odd rates) | bounded clip length, finite-sample check, rate/channel limits, analyzer output validation | — |
| Resource exhaustion / worker abuse | bounded queue, bounded concurrency, per-op deadlines, abandoned-worker cap shared with Phase 7 | — |
| Adapter compromise | contract validation of adapter outputs, `forbid(unsafe)`, no native code | native adapters later need review |
| Supply chain | no new dependency; `cargo deny` | — |
| Sensitive inference | characteristic registry excludes demographic/health/emotion; tests assert none emitted | — |

## 13. Resource management plan

`VoiceSettings` (validated): `max_concurrent_jobs` (default 2),
`job_queue` (16), `max_clip_ms` (30 000), `max_samples_per_enrollment`
(8), `max_enrollments` (8), `max_profiles` (64), `max_representation_dims`
(1024), `job_deadline_ms` (5 000), `result_ttl_ms` (60 000),
`profile_default_ttl_ms` (session), `stall_timeout_ms`. Workers count
toward `orchestration.max_abandoned_workers`. Overflow → typed refusal
(`voice.capacity_exhausted`, `voice.queue_full`), never unbounded
buffering. Capacity recovery tested.

## 14. Testing matrix

| Category | Planned tests |
|---|---|
| Unit | DSP features on synthetic harmonic signals with known f0/levels; config validation; state machines; policy decisions |
| Contract | serde round trips for every type; capability honesty (an adapter cannot be asked for undeclared ops); representation validation |
| Integration | facade → runtime → worker → events for analyze, enroll, compare, create (scripted), revoke, delete |
| Lifecycle | every enrollment/profile/grant/job transition, including invalid ones |
| Concurrency | N simultaneous jobs vs `max_concurrent_jobs`; multi-session isolation |
| Cancellation | queued, running, delayed worker, during shutdown, during restart |
| Fault injection | adapter panic, error, timeout, invalid output, queue saturation, exhaustion, partial init, shutdown timeout |
| Privacy | no biometric data in logs/events/health/metrics; unauthorized access; revocation; retention expiry; deletion verified (`ErasureReport.verified`); sensitive-inference absence |
| Resource | bounded queue/concurrency, refusal and recovery, abandoned accounting |
| Regression | `verify.sh`, MSRV, Talktual gates |
| Cross-platform | verify.sh cross targets (compile only) |
| Repeated | lifecycle/fault/concurrency suites ×5 |

## 15. Evaluation plan

All data synthetic, generated in code (no download, no human voice):
* **Analysis**: harmonic/pulse-train "voices" with known f0 (80–400 Hz),
  jitter, levels, noise at set SNRs, clipping, silence → pitch error
  (Hz, %), voiced-ratio accuracy, monotone degradation with noise,
  correct rejection of silence/noise-only input.
* **Representation**: determinism, dimension/version validation,
  compatibility matrix, cost per second of audio.
* **Similarity**: same-generator vs different-generator synthetic
  "voices" (score separation **on synthetic signals only**), incompatible
  rejection, calibration stated as absent.
* **Enrollment / creation**: lifecycle and policy behaviour (scripted
  creator); no speech-quality claims.

Results go to `phase-8-evaluation.md`, labelled synthetic; a pinned gate
in `verify.sh`.

## 16. Dependency proposal

None. DSP from `ce-audio-intel` (own FFT). Integrity: structural
validation + FNV fingerprint (non-cryptographic; documented). A
cryptographic hash would need a new crate (D7).

## 17. Licensing assessment

No new crates → no change. Future model adapters must be assessed
individually (weights licences often restrict commercial or biometric use).

## 18. Implementation sequence

8.1 contracts → 8.2 analysis + DSP analyzer → 8.3 characterization +
representations → 8.4 policy, grants, enrollment, profiles, erasure →
8.5 similarity + consistency → 8.6 creation contracts + scripted creator
→ 8.7 runtime integration → 8.8 hardening, evaluation, docs → 8.9
audit/handoff. One verified commit (or more) per step; progress kept in
`phase-8-progress.md` and the ledger.

**As executed (note added in Phase 8.8; the plan above is kept as
written).** Owner decisions changed two steps:
* 8.6 became comparison semantics and evaluation foundation (Option A).
  No scripted creator was built.
* 8.7 became lifecycle comparison integration. Runtime integration and
  the job service (D5) were deferred to a later phase that has not been
  named.

8.8 and 8.9 keep their titles. The current status is in
`phase-8-progress.md`, and the requirement mapping in
`phase-8-traceability.md`.

## 19. Risk register

| Risk | Likelihood | Impact | Response |
|---|---|---|---|
| DSP pitch tracking unreliable on real speech | medium | medium | evaluate on synthetic only; report "real speech untested"; confidence from voicing strength |
| Statistical representation mistaken for identity | medium | high | `kind = acoustic_statistics`; similarity labelled acoustic; no verification capability without a validated model |
| Host misuse of grants (false consent) | medium | high | documented attestation boundary; audit events; restricted ops |
| Scope creep into Phase 9 (playback) | low | medium | creation returns configs/artifact refs only |
| Touching Phase 7 orchestration | low | medium | voice as runtime job service (D5) |
| Large public API surface | medium | low | facade grouped under `voice_*`, contracts versioned |
| No real creation possible without models | certain | — | requires approval; fake adapter only, clearly labelled |

## 20. Deferred items (planned, not part of initial Phase 8 unless approved)

* Identity embeddings and identity verification (needs a validated model).
* Real voice generation and voice transformation (needs models).
* Adaptation / training / fine-tuning (contracts only).
* Persistent profile storage (D3).
* Live-stream voice characterization as a pipeline stage (D5).
* Speech delivery and playback (Phase 9).

## 21. Approval gates and decisions requested

| ID | Decision | Proposed default |
|---|---|---|
| D1 | **Branch and push.** Your standing rule says push only to `deepak/gallant-hamilton-wegi2i`; this session is configured for `claude/youthful-cannon-l2se16`. Which should carry Phase 8? | work on `claude/youthful-cannon-l2se16`, push only after you confirm |
| D2 | Ship real deterministic DSP adapters (`ce.voice.dsp` analyzer, `ce.voice.stats` acoustic representation, cosine comparator) with no dependencies | yes |
| D3 | Persistence: **none** in Phase 8 (Temporary and Session profiles in memory; Persistent kind defined but refused with `voice.persistence_not_approved`) | yes, no persistence |
| D4 | Operation-scoped `VoiceGrant`s on top of the existing session `voice_profile` consent, without changing the Phase 1 `ConsentPurpose` enum | yes |
| D5 | Voice ops as a bounded runtime job service (no new Phase 7 `StageKind`); live-stream characterization deferred | yes |
| D6 | Voice creation: contracts + policy + scripted creator only; real generation deferred | yes |
| D7 | Profile integrity with FNV fingerprints (non-cryptographic) — or approve a SHA-256 crate (e.g. `sha2`, MIT/Apache) | FNV now, document |
| Gate | Any model/weights download, native runtime, dataset, remote provider, persistent biometric storage | not requested now |
