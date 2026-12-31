# Communication Engine — Architecture

Status: Phase 1 foundation, Phase 2 audio foundation, Phase 3 audio
intelligence, Phase 4 speech recognition & language intelligence pipeline
Phase 5 semantic & contextual intelligence, Phase 6 translation
intelligence and Phase 7 streaming orchestration & timing intelligence
(independent audit pending), implemented and verified on
Linux x86_64. Phase 9 speech delivery & playback is implemented and
verified with a scripted synthesizer and the fake audio backend only (no
real synthesizer, no audio hardware; see
[delivery.md](docs/architecture/delivery.md) and
[the Phase 9 verification report](docs/phases/PHASE9_VERIFICATION_REPORT.md)).
Phase 10 conversation assembly (speakers, segments, turns, overlaps) is
implemented and verified with synthetic and scripted evidence only (no
diarization provider; see ADR-0036 and
[the Phase 10 report](docs/phases/phase-10-report.md)).
Phase 11 session memory, timeline and REWIND is implemented and verified
with synthetic events, the fake audio backend and the bridge's scripted
recognizer only. Memory is in-process (no disk persistence, no audio
retained; see ADR-0037 and
[the Phase 11 report](docs/phases/phase-11-report.md)).
Phase 12 routing, circuits and fallback is implemented and verified with
scripted and failing test adapters and the bridge's scripted recognizer
only. It is off without a `RoutePolicy`, and every threshold comes from
the host (see ADR-0038 and
[the Phase 12 report](docs/phases/phase-12-report.md)).
Phase 13 modalities, devices, permissions and captions is implemented and
verified with synthetic inputs, the fake audio backend and the scripted
recognizer only. It is off without a `ModalityPolicy`; no OCR capability
ships and the engine never receives pixels (see ADR-0039 and
[the Phase 13 report](docs/phases/phase-13-report.md)).
See the
[Phase 1](docs/phases/phase-1-report.md),
[Phase 2](docs/phases/phase-2-report.md),
[Phase 3](docs/phases/phase-3-report.md),
[Phase 4](docs/phases/phase-4-report.md),
[Phase 5](docs/phases/phase-5-report.md),
[Phase 6](docs/phases/phase-6-report.md) and
[Phase 7](docs/phases/phase-7-report.md) reports. APIs are
**provisional**.

The Communication Engine (CE) is a product-agnostic Rust foundation for a
communication intelligence engine. Talktual is its first consumer, not its
boundary. Phase 1 provides contracts, a runtime, a registry, bounded event
flow, lifecycle, cancellation, sessions, a test kit, a public facade and a mock
module. Phase 2 adds the audio foundation — device discovery, format
negotiation, capture and playback streams, bounded real-time handoff,
timestamps, device-change handling and a capture authorization gate (see
[audio.md](docs/architecture/audio.md)). Phase 3 adds signal analysis in
`ce-audio-intel` — voice activity, candidate segments and endpoints,
silence windows, quality, a closed set of signal conditions, adaptive and
resource policy — fed by a bounded, non-blocking tap on capture streams (see
[audio-intelligence.md](docs/architecture/audio-intelligence.md)). Phase 4
adds `ce-speech` — the ASR adapter boundary, revisioned streaming
transcripts with stable/committed text and finalization, Phase 3 hint
integration, text language observations with explicit scope and
abstention, supervised bounded recognition workers, and replay/evaluation
(see [speech.md](docs/architecture/speech.md)). A real English recognizer
(sherpa-onnx streaming Zipformer INT8) is an optional adapter in
`adapters/ce-asr-sherpa`. It is built outside the workspace because it
links native libraries and needs Rust ≥ 1.89, and it has been evaluated on
synthetic speech only. Tests use a scripted adapter, and pipeline
evaluation uses an oracle adapter.
Phase 6 adds `ce-translate` (see
[translation.md](docs/architecture/translation.md)): revision-linked
translation results with explicit states, withdrawal and typed
unavailable outcomes; capability-driven pair support; explicit
source-language policy; policy-controlled fallback and privacy; bounded
Phase 5 hints; terminology profiles with protected spans; a supervised
bounded worker. Shipped adapters are a deterministic translation memory
and a scripted adapter; real MT is blocked pending approval.
Phase 7 adds `ce-orchestrate` and runtime pipelines (see
[orchestration.md](docs/architecture/orchestration.md)):
* validated stage graphs, with required and optional stages,
  dependency-ordered start and rollback, `drain`/`cancel` stop, reset,
  and restart with a new epoch;
* engine-wide worker generations, so outputs of replaced or abandoned
  workers are never published;
* explicit degraded operation;
* a pure observer for revision reconciliation, causal checks,
  sample-clock timeline normalization, latency and deadline outcomes;
* an unbiased data select behind command priority in the control loop.
Phase 5 adds `ce-semantic`:
* typed, versioned observations (entities, relations, references,
  optional acts) linked to transcript revisions and spans, with epistemic
  status, uncertainty, evidence and provenance;
* stable identity across revisions; stale rejection; stabilization,
  finalization, retraction and correction cascades;
* scoped, bounded, expiring, ephemeral context; locality policy; domain
  profiles as validated data;
* a supervised coalescing worker and a deterministic English rule adapter.

See [semantic.md](docs/architecture/semantic.md). (Translation was added
in Phase 6.)

Phase 8 adds `ce-voice`, a **library crate**: voice analysis, acoustic
representations, similarity and a grant-scoped profile lifecycle. See
[voice.md](docs/architecture/voice.md).
* **It is an exception to "hosts depend on `communication-engine` only"
  below.** The facade does not depend on `ce-voice`, and there is no
  voice runtime state, job service or event variant. Runtime integration
  (D5) is deferred to a later phase.
* There is no diarization, TTS or voice creation, and nothing infers
  demographic, health or emotional traits (the characteristic registry
  prohibits them).
* There are no latency or device claims: no audio hardware has been
  tested.

Phase 9 adds `ce-delivery` and a runtime speech-output stage (see
[delivery.md](docs/architecture/delivery.md), ADR-0034 and ADR-0035):
* a host moves the `PlaybackWriter` of an open playback stream into
  `Engine::start_speech_output`;
* requests (`deliver_speech`) carry text and a Phase 8 `CreationResult`;
  synthesized chunks are sequenced (in order only; duplicates rejected;
  gaps fail), bounded, paced by device-played frames, and controllable
  (pause, resume, skip, interrupt, cancel; replay unsupported);
* corrections supersede by utterance revision, at most once;
* policy fails closed: profile voices need `voice_profile` consent, an
  authorization context and a `VoiceUseAuthorizer`. The real Phase 8
  lifecycle denies them (`create` is not served). Withdrawn consent
  revokes queued and playing deliveries;
* the only shipped synthesizer is scripted (test tones, not speech);
  a real TTS engine is blocked pending approval.

Phase 10 adds `ce-conversation` and an inline conversation stage in the
runtime core (see ADR-0036):
* per session, published transcript revisions become speaker segments,
  turns (regular, interruption, backchannel) and overlap intervals, each
  revisioned with the revision it supersedes;
* speaker evidence is non-biometric only: stream bindings, host or user
  assertions (`assert_speaker`) and normalized provider labels
  (`submit_speaker_evidence`). Without evidence a segment stays unknown;
  labels are session-local hypotheses, never identities;
* corrections (reassign, merge, split, retire, relabel) are explicit
  events; all state is bounded and overflow is reported;
* conversation events carry no text (`Personal` or `Operational`).

Phase 11 adds `ce-memory` and an inline memory stage in the runtime core
(see ADR-0037):
* opt-in only: memory records when the session has `Retention` consent,
  a non-`Ephemeral` retention and an explicit `MemoryPolicy` (purpose,
  classes, retention, exhaustion behaviour). Otherwise it refuses with a
  stable code;
* an append-only journal of the policy's classes (transcript,
  conversation, semantic, translation, lifecycle), each record sealed
  with a non-cryptographic fnv1a64 checksum; `Biometric` and `Secret`
  events are never recorded;
* a timeline ordered by (event time, journal sequence), transcript
  revision chains linked to speakers, media references (audio
  `unavailable: not_retained`), a per-stream clock map (offset, drift,
  residual, discontinuities);
* REWIND cursors (final text or as it happened) whose windows report
  coverage, gaps and sync uncertainty and never fabricate content;
* bounded records and cursors, retention expiry, quarantine on checksum
  mismatch, index rebuild, revocation and verified erasure (the engine
  implements `DataErasure`). Memory lives in the engine process only.

Phase 12 adds `ce-route` and an inline routing stage in the runtime core
(see ADR-0038):
* off by default: without a `RoutePolicy` adapter selection, events and
  errors are those of the earlier phases;
* a host default and per-session policies that may tighten but never
  loosen privacy rules and bounds;
* a deterministic router: privacy, consent, capability, circuit and budget
  filter (every broken rule is reported); an explicit choice, preference
  and registration order only order what is left. Load never reorders;
* a governor that reads existing telemetry only (no CPU, GPU, memory or
  thermal estimates); stale or missing telemetry never widens admission;
* engine-wide circuits per adapter and domain, and fallback between
  workers only before anything was published. All numbers come from the
  host; the engine has none;
* route events, status and refusals carry no content (`Operational`);
  `redact_providers` hides adapter ids in them. Memory does not record
  them.

Phase 13 adds `ce-modality` and an inline modality stage in the runtime
core (see ADR-0039):
* opt-in per session with a `ModalityPolicy` over a closed set (audio,
  visual frames, OCR, captions); what is not enabled is refused with a
  typed error, and without a policy nothing changes;
* audio wraps the Phase 2 path: its permission is derived from `Capture`
  consent and the platform permission, so revocation stops capture through
  the existing gate; its devices come from the device catalog under
  session-scoped ids, without names, with hot-plug and format negotiation;
* visual frames are references (metadata), never pixels; their permission
  is reported per side and scope, and both sides must be granted. OCR is a
  hypothesis about a frame still held, normalized from an adapter's
  output; no OCR adapter ships (D-08);
* one envelope for every observation, aligned to the session clock with
  the Phase 11 clock-map rules (never extrapolated), per-source order with
  gaps reported and never filled;
* captions from the session's own transcript revisions and speaker
  segments, under the user's preferences; health per modality and a
  capture indicator. Nothing is persisted; memory does not record
  modality events.

## 1. Crates and dependency direction

```
            ┌────────────────────────────┐
 hosts ───► │ communication-engine       │  facade (public) + runtime (private)
 (apps,     │  Engine, EngineBuilder,    │  deps: ce-core, tokio, tokio-util, uuid
  SDKs,     │  EventSubscription         │  feature `tracing`: TracingSink
  tests)    └─────────────┬──────────────┘
                          │ re-exports as `contracts`
                          │ re-exports as `audio`, `audio_intel`, `speech`, `semantic`, `translation`, `delivery`, `conversation`, `memory`, `route`, `modality`
            ┌─────────────▼──────────────┐
            │ ce-modality (Phase 13)     │  modality policy, derived permissions,
            │                            │  scoped devices, visual frame refs,
            │                            │  OCR normalization, captions, health
            │                            │  (pure; deps: ce-core, ce-memory)
            └────────────────────────────┘
            ┌─────────────▼──────────────┐
            │ ce-route (Phase 12)        │  policy merge, router, governor,
            │                            │  circuits, retry schedule (pure,
            │                            │  injected time; deps: ce-core only)
            └────────────────────────────┘
            ┌─────────────▼──────────────┐
            │ ce-memory (Phase 11)       │  journal, timeline index, transcript
            │                            │  revision store, sync map, REWIND,
            │                            │  retention, integrity, erasure
            │                            │  (deps: ce-core, serde_json)
            └────────────────────────────┘
            ┌─────────────▼──────────────┐
            │ ce-conversation (Phase 10) │  speaker attribution, floor (turns),
            │                            │  overlaps, corrections, evaluation
            │                            │  (deps: ce-core only)
            └────────────────────────────┘
            ┌─────────────▼──────────────┐
            │ ce-delivery (Phase 9)      │  synthesizer boundary, scripted synthesizer,
            │                            │  chunk assembler, delivery controller, output
            │                            │  driver threads (deps: ce-core, ce-audio,
            │                            │  ce-orchestrate, tokio sync)
            └────────────────────────────┘
            ┌─────────────▼──────────────┐
            │ ce-orchestrate (Phase 7)   │  pipeline graph, generations, reconciliation,
            │                            │  timeline, latency, observer (deps: ce-core only)
            └────────────────────────────┘
            ┌─────────────▼──────────────┐
            │ ce-translate (Phase 6)     │  translation adapter boundary, memory/scripted
            │                            │  adapters, fidelity, processor, worker, eval
            │                            │  (deps: ce-core only)
            └────────────────────────────┘
            ┌─────────────▼──────────────┐
            │ ce-semantic (Phase 5)      │  semantic adapter boundary, rule/scripted
            │                            │  adapters, context, processor, worker, eval
            │                            │  (deps: ce-core only)
            └────────────────────────────┘
            ┌─────────────▼──────────────┐
            │ ce-speech (Phase 4)        │  ASR adapter boundary, scripted/oracle
            │                            │  adapters, transcript revisions, LID
            │                            │  (whichlang), recognizer, workers, eval
            └─────────────┬──────────────┘
            ┌─────────────▼──────────────┐
            │ ce-audio-intel (Phase 3)   │  framer/features, VAD adapters, hysteresis,
            │                            │  segments, quality, conditions, policy,
            │                            │  supervised analysis workers, eval/replay
            └─────────────┬──────────────┘
            ┌─────────────▼──────────────┐
 adapters ► │ ce-audio (Phase 2)         │  AudioBackend trait, rt endpoints (rtrb),
            │                            │  conversion, stream workers; feature
            │                            │  `cpal`: cpal adapter
            └─────────────┬──────────────┘
            ┌─────────────▼──────────────┐
 modules ─► │ ce-core                    │  types + contracts, runtime-agnostic
 adapters   │  ids, errors, config,      │  deps: serde, semver, uuid (no rng)
            │  lifecycle, module, event… │  no async runtime, no I/O
            └─────────────▲──────────────┘
            ┌─────────────┴──────────────┐
            │ ce-testkit (tests only)    │  mock module/provider, manual clock,
            └────────────────────────────┘  sequential ids, recorder, fixtures

            ┌────────────────────────────┐
 hosts ───► │ ce-voice (Phase 8)         │  voice analysis, representation, similarity,
 (direct;   │                            │  lifecycle (grants, profiles, erasure), eval
  no facade)│                            │  deps: ce-core, ce-audio-intel; not wired
            └────────────────────────────┘  into the facade or runtime (D5)
```

* **Modules and adapters depend on `ce-core` only.** They never link the
  runtime or an executor, so a module can be tested with any harness and the
  runtime can change without touching modules.
* **Hosts depend on `communication-engine` only.** The runtime is `pub(crate)`
  behind the facade; Rust visibility, not convention, enforces the boundary.
* Nothing in CE depends on Talktual or any product, UI, transport, database,
  cloud vendor or speech provider. See
  [Talktual integration](docs/architecture/talktual-integration.md).

The spec's logical layers map onto crates as follows (rationale: ADR-0001):

| Logical layer (spec §3) | Where |
| --- | --- |
| Foundation/Types | `ce-core`: `ids`, `version`, `time`, `value`, `privacy`, `error`, `resource`, `config` |
| Contracts | `ce-core`: `module`, `capability`, `event`, `command`, `session`, `health`, `provider`, `observability`, `lifecycle` |
| Runtime | `communication-engine/src/runtime/` (private) |
| Facade | `communication-engine/src/lib.rs` |
| Modules | future crates depending on `ce-core`; Phase 1 has only the mock |
| Adapters | `ce-core::provider` contract; mock in `ce-testkit` |
| Assurance | `ce-testkit`, `tests/`, `examples/`, `scripts/verify.sh`, CI workflow, docs |

## 2. Runtime model

One **core task** owns all runtime state (registry, module table, sessions,
event sequence counter). Hosts talk to it through a bounded command queue;
modules talk to it through a bounded ingress queue. Each started module runs in
its own **actor task**, which owns the module instance and its supervised
background tasks.

```
 Engine ──commands (bounded, admission policy)──► Core task ──► broadcast (bounded) ──► EventSubscription(s)
                                                    │  ▲
                        ctrl (bounded, priority)    │  │ ingress (bounded): module events,
                        events (bounded mailbox)    ▼  │ task/handler failure reports
                                               Module actor ──JoinSet──► supervised tasks
```

* **One async runtime: Tokio**, the caller's. CE never creates a runtime
  (ADR-0002). It works on current-thread and multi-thread runtimes (both
  tested).
* **Control plane only.** This async runtime is not, and must never become, a
  real-time audio path ([realtime.md](docs/architecture/realtime.md)).
* **No detached tasks.** The core's handle is held by `Engine`; actor handles
  by the core; module tasks by the actor's `JoinSet`. Shutdown joins
  everything or aborts it after its deadline.
* **No locks around runtime state.** Single ownership by the core.

Details: [lifecycle](docs/architecture/lifecycle.md),
[events and queues](docs/architecture/events.md),
[errors and health](docs/architecture/errors-and-health.md),
[privacy](docs/architecture/privacy.md).

## 3. Public facade

```rust
let engine = Engine::builder().config(cfg).build()?;   // validate config, spawn core
let mut events = engine.subscribe()?;                   // bounded, lag-reporting stream
engine.register_module(factory).await?;                 // descriptor only, no instance
engine.capabilities().await?;                           // discovery (+ find_capability)
engine.start().await?;                                  // resolve → validate → init → start
let s = engine.create_session(SessionConfig::default()).await?;
engine.health().await?;                                 // probes modules
engine.start_analysis(stream, None).await?;             // Phase 3
engine.start_recognition(stream, None).await?;          // Phase 4 (adapters via builder.asr_adapter)
engine.start_semantics(stream, None).await?;            // Phase 5 (rule adapter by default; builder.semantic_adapter)
engine.start_translation(stream, Some(cfg)).await?;     // Phase 6 (needs builder.translation_adapter and a target)
engine.start_pipeline(stream, spec).await?;             // Phase 7: validated graph of the stages above
engine.start_speech_output(writer, None).await?;        // Phase 9 (needs builder.synthesis_adapter; writer from open_playback)
engine.deliver_speech(stream, request).await?;          // Phase 9: queued, paced, controllable speech
engine.start_conversation(session, None).await?;        // Phase 10: speakers, turns, overlaps
engine.assert_speaker(session, assertion).await?;       // Phase 10: who is speaking (not identity)
engine.start_memory(session, policy).await?;            // Phase 11: needs Retention consent and a non-ephemeral session
engine.query_timeline(session, query).await?;           // Phase 11: records in (event time, sequence) order
engine.open_rewind(session, request).await?;            // Phase 11: then step_rewind / seek_rewind / close_rewind
engine.erase_memory(session).await?;                    // Phase 11: verified erasure (also on revoke and session close)
engine.set_route_policy(Some(session), Some(policy)).await?; // Phase 12: `None` session = host default; `None` policy clears
engine.route_status(session).await?;                    // Phase 12: decisions, circuits, counters, telemetry age
engine.capability_descriptors().await?;                 // Phase 12: what each registered adapter declares
engine.start_modalities(session, policy).await?;        // Phase 13: opt-in modalities; then modality_status / stop_modalities
engine.register_modality_source(session, spec).await?;  // Phase 13: a visual or OCR source (scoped id, no names)
engine.report_modality_permission(session, r).await?;   // Phase 13: visual permission per side and scope (audio is derived)
engine.submit_modality(session, input).await?;          // Phase 13: a frame reference or OCR output; validated and aligned
engine.negotiate_device_format(session, id, pref, ch).await?; // Phase 13: Phase 2 rules for a scoped device
engine.execute(Command::…).await?;                      // typed, serializable commands
engine.shutdown().await?;                               // bounded, reports per module
```

The facade version is `FACADE_API_VERSION = "0.1"` (provisional). Commands,
outcomes, events and configuration are `serde`-serializable so a later FFI,
IPC or SDK layer can carry them unchanged.

## 4. Configuration

`EngineConfig { config_version, runtime: RuntimeConfig, modules }` — typed,
validated at `build()`, partial documents override defaults, unknown fields are
rejected, unsupported versions are rejected, and secret-looking keys must use
`{"secret_ref": "NAME"}` references instead of literal values. CE reads no
files or environment variables; the host chooses the source. Defaults are
documented on `RuntimeConfig`.

## 5. Decisions

ADRs in [docs/architecture/adr](docs/architecture/adr/):
0001 workspace and crates · 0002 async runtime and concurrency · 0003 module
contract · 0004 event model · 0005 lifecycle · 0006 errors · 0007 privacy ·
0008 real-time boundary · 0009 dependencies and licensing · 0010 audio
backend selection · 0011 audio stream architecture · 0012 audio
normalization contract · 0013 capture authorization gate · 0014 audio
intelligence architecture · 0015 VAD selection · 0016 analysis results and
units · 0017 analysis privacy · 0018 analysis resource policy · 0019
speech architecture · 0020 ASR and language-ID selection · 0021 transcript
revision semantics · 0022 language observations · 0023 real-ASR baseline
(sherpa-onnx) · 0024 Talktual ↔ CE bridge · 0025 semantic layer and
contracts · 0026 rule baseline and semantic evaluation · 0027 translation
layer and contracts · 0028 translation adapters and selection · 0029
translation revisions, context precedence and privacy · 0030 orchestration
pipelines and graph validation · 0031 lifecycle epochs and stale-output
rejection · 0032 timeline, causality and latency · 0033 control-plane
scheduling fairness · 0034 speech delivery architecture · 0035 delivery
policy and revocation · 0036 conversation assembly · 0037 communication
memory and REWIND · 0038 routing and resilience · 0039 modalities, devices,
permissions and captions.
