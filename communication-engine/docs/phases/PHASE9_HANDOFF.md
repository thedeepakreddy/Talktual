# Phase 9 handoff — Speech Delivery & Playback Intelligence

Status: **implemented and verified with a scripted synthesizer and the
fake audio backend; committed and pushed to `main` with owner approval;
audited**. The audit (`PHASE9_AUDIT.md`) found four defects (F9-1 to
F9-4) and fixed them, with tests. Closure record: `PHASE9_CLOSURE.md`.
Evidence: `PHASE9_VERIFICATION_REPORT.md`, `PHASE9_AUDIT.md` §5. Design
and as-built record: `PHASE9_ARCHITECTURE.md` (§16), ADR-0034, ADR-0035
(both amended by the audit), `docs/architecture/delivery.md`.

## What exists

| Area | Where |
|---|---|
| Contracts (requests, chunks, states, controls, capabilities, status, events, codes, `VoiceUseAuthorizer`) | `crates/ce-core/src/delivery/` |
| Commands, outcomes, event payload, latency metrics, health fields | `ce-core` `command.rs`, `event.rs`, `orchestration/model.rs`, `health.rs` |
| Chunk assembler, delivery controller (pure) | `crates/ce-delivery/src/{assembler,controller}.rs` |
| Synthesizer boundary, scripted synthesizer with faults | `crates/ce-delivery/src/{synth,scripted}.rs` |
| Output seam (`PlaybackWriter`, memory double) | `crates/ce-delivery/src/output.rs` |
| Driver and synthesis threads | `crates/ce-delivery/src/worker.rs` |
| Runtime stage (policy, generations, consent hooks, lifecycle) | `crates/communication-engine/src/runtime/core/delivery.rs` |
| Facade | `Engine::{start_speech_output, deliver_speech, control_delivery, speech_output_status, stop_speech_output, synthesizers}`, `EngineBuilder::{synthesis_adapter, voice_use_authorizer}`, `StartSpeechOutputError` |
| Phase 8 bridge | `impl VoiceUseAuthorizer for VoiceLifecycle` (`ce-voice/src/lifecycle/profiles.rs`) |
| Playback progress | `PlaybackWriter::{progress, is_open}` (`ce-audio`) |
| Measurements | `cargo run --release -p ce-delivery --example delivery_bench` |
| Gates | `scripts/verify.sh` step "speech delivery (Phase 9)"; `ce-delivery` in the cross-target checks |

## How to use it (host)

1. Register a synthesizer on the builder (`synthesis_adapter`). For tests,
   `ce_delivery::ScriptedSynthesizer` (test tones, `implementation:
   scripted`).
2. Optionally install a voice-use authorizer (`voice_use_authorizer`).
   Without one, profile voices are denied. `VoiceLifecycle` denies them
   too, as `restricted`, until `create` is served.
3. `open_playback` → `start_audio` → `start_speech_output(writer, cfg)`.
   On refusal, `StartSpeechOutputError.writer` hands the writer back,
   including on `queue.saturated`. The writer may already have played
   audio; the output starts where the stream is.
4. `deliver_speech(stream, SpeechDeliveryRequest { text, voice, … })`
   returns a `DeliveryReceipt`. Follow `EventPayload::Delivery`: exactly
   one `ended` per accepted delivery, also when the driver stalls. A
   request answered with `delivery.reply_timed_out` is cancelled and never
   plays.
5. Controls via `control_delivery`. Corrections via `utterance { key,
   revision }` or `replaces`.

## Blocked (needs an owner decision or approval)

* **B-1, real TTS.** Needs an approved engine, model or remote API, a
  licence review, and possibly credentials. The adapter boundary
  (`SynthesisFactory`/`SpeechSynthesizer`) is ready, and its contract is
  tested with the scripted synthesizer. Options:
  * a local engine adapter built outside the workspace, like
    `ce-asr-sherpa`;
  * platform TTS through the host;
  * an approved remote API under `allow_remote` and `remote_processing`
    consent.
* **B-2, personalized (profile-based) speech.** Blocked by Phase 8 policy
  (`create` is not served). Serving it needs its own review (consent
  wording, misuse and impersonation controls, audit). Nothing in Phase 9
  widens Phase 8 policy.

## Open decisions (defaults chosen, configurable)

| # | Decision | Default |
|---|---|---|
| D-1 | Correcting a completed utterance | `completed_correction = play` |
| D-2 | Queued deliveries on interrupt | `interrupt_disposition = keep_queued` |
| D-3 | Resampling | Not done: the synthesizer must produce the stream rate |
| D-4 | Ducking, volume, mixing | Not implemented; capabilities say `false` |
| D-5 | Speaking translations automatically (a pipeline stage) | Not done: product decision |

## Known limitations

* **Soft pause and interrupt.** Up to `lead_ms` plus one block of audio
  already handed to the device still plays. It is reported and measured
  as `residual_ms`.
* **Hung synthesizer.**
  * A provider that never returns is detached after 200 ms at output
    stop. It leaves one thread running until the provider returns.
  * Its output is stale and never played.
  * Detached synthesis threads are not counted in the abandoned-worker
    gauge.
* **Stalled driver.**
  * The core ends the driver's accepted deliveries (`failed`,
    `delivery.internal`) and publishes `OutputEnded` on its behalf, using
    the last status the core obtained.
  * Tested at engine level since the audit (F9-2).
* **Stale delivery events.** They are counted and logged, but no
  orchestration `StaleOutputRejected` event is published, because
  delivery is not a pipeline stage. Engine-level stale admission has no
  dedicated test; it uses the same `admit()` that Phase 7 tests.
* **Untested environments.** No real synthesizer, no audio hardware, no
  real-time or latency claim beyond the synthetic measurements, and no
  cross-platform runtime test (only compile checks).
* **Scope of the authorizer.** It is called on the core task and by the
  driver every 250 ms, so it must be fast and must not block.
  `VoiceLifecycle` takes `ce-voice`'s state lock there (audit O-1).
* **Synthesizer start-up.** `create()` plus `start()` taking more than
  2 × `chunk_timeout_ms` fails the output as `provider_hung` (audit O-2).
  A real engine that loads a model needs a load budget (B-1).
* **Further audit observations** O-3 to O-7 are in `PHASE9_AUDIT.md` §4.

## Next recommended phase

Pick one, by owner decision:

* **Phase 9R / B-1, a real local TTS adapter**, behind approval. For
  example, an out-of-workspace adapter like `ce-asr-sherpa`. Evaluate it
  for latency, first-chunk time, underruns on real devices, and licence.
  This is the step that turns Phase 9 from "verified plumbing" into
  speech.
* **Independent re-check of the audit fixes** F9-1 to F9-4 in a fresh
  session, the same practice as Phases 6 to 8, before personalized
  speech is ever considered. The audit itself is done
  (`PHASE9_AUDIT.md`).
* **Hardware validation** of playback pacing on the cpal backend with a
  real output device (needs a machine with audio hardware).
