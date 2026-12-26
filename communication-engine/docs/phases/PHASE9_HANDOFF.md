# Phase 9 handoff — Speech Delivery & Playback Intelligence

Status: **implemented and verified with a scripted synthesizer and the
fake audio backend; committed and pushed to `main` with owner approval**.
Evidence: `PHASE9_VERIFICATION_REPORT.md`. Design and as-built record:
`PHASE9_ARCHITECTURE.md` (§16), ADR-0034, ADR-0035,
`docs/architecture/delivery.md`.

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
   On refusal, `StartSpeechOutputError.writer` hands the writer back.
4. `deliver_speech(stream, SpeechDeliveryRequest { text, voice, … })`
   returns a `DeliveryReceipt`. Follow `EventPayload::Delivery`: exactly
   one `ended` per accepted delivery.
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
  * The core publishes `OutputEnded` on the driver's behalf, using the
    last status the core obtained.
  * This path has no engine-level test.
* **Stale delivery events.** They are counted and logged, but no
  orchestration `StaleOutputRejected` event is published, because
  delivery is not a pipeline stage. Engine-level stale admission has no
  dedicated test; it uses the same `admit()` that Phase 7 tests.
* **Untested environments.** No real synthesizer, no audio hardware, no
  real-time or latency claim beyond the synthetic measurements, and no
  cross-platform runtime test (only compile checks).
* **Scope of the authorizer.** It is called on the core task and by the
  driver every 250 ms, so it must be fast and must not block.

## Next recommended phase

Pick one, by owner decision:

* **Phase 9R / B-1, a real local TTS adapter**, behind approval. For
  example, an out-of-workspace adapter like `ce-asr-sherpa`. Evaluate it
  for latency, first-chunk time, underruns on real devices, and licence.
  This is the step that turns Phase 9 from "verified plumbing" into
  speech.
* **Independent audit of Phase 9**, the same practice as Phases 6–8:
  races, revocation timing, thread lifecycle and the residual bound,
  before personalized speech is ever considered.
* **Hardware validation** of playback pacing on the cpal backend with a
  real output device (needs a machine with audio hardware).
