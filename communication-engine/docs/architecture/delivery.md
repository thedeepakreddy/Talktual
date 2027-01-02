# Speech delivery & playback (Phase 9)

Phase 9 speaks text with a Phase 8 voice through ordered, bounded, paced
and interruptible playback on an existing Phase 2 playback stream. The
only shipped synthesizer is **scripted**: it produces deterministic test
tones, not speech, and every status and event says so (`scripted: true`).
A real TTS engine is blocked pending approval (B-1).

Decisions: ADR-0034 (architecture, pacing) and ADR-0035 (policy,
revocation, corrections). Design and as-built record:
`docs/phases/PHASE9_ARCHITECTURE.md` (§16 is authoritative). Evidence:
`docs/phases/PHASE9_VERIFICATION_REPORT.md`.

```text
host: open_playback ─► PlaybackWriter ─move─► Engine::start_speech_output
                                                 │  policy at start: session active, synthesizer
                                                 │  selection, remote rules, format (no resampling)
host: deliver_speech(text, CreationResult) ─► runtime core
        policy: session · remote consent · capabilities · profile voices:
        voice_profile consent + RequestContext (same session) + VoiceUseAuthorizer
                                                 │ Intake (text moves; never logged)
                                                 ▼
             ce-delivery driver thread (per output) ──────────── synthesis thread (per output)
               DeliveryController (pure)                            one job at a time, in play order
                 queue · corrections · controls · deadlines         SpeechSynthesizer::start → next_chunk
                 ChunkAssembler (in order; dup reject; gap fails)   cancellable; bounded hand-off (4)
                 pacing: write while written − played < lead_ms ◀── chunks
                 completion only when played ≥ end
               OutputPort ─► PlaybackWriter ─► bounded queue ─► ring ─► device
                                                 │
             DeliveryEvent (tagged with the output's generation) ─► core: admit() ─►
             EventPayload::Delivery (topic Delivery, Operational, stream's session)
```

## Behaviour

* **Order.** One delivery plays at a time, in acceptance order; the next
  starts only after the previous one completed or ended. An interrupting
  request or a correction goes first.
* **Completion** is declared only when the device has played every frame.
* **Stream positions.** The output starts where the stream is. Audio the
  host wrote on it before handing the writer over plays first. It is not
  the output's: pacing and completion count from where it ends, and it is
  not in `frames_played`.
* **Pacing and residual.** At most `lead_ms` (default 120) of audio is
  handed to the device ahead of playback. Pause, interrupt, cancel and
  revocation therefore leave at most `lead_ms` plus one block playing
  (the residual, reported as `residual_ms` and measured). Pause is soft
  (`pause: soft { bound_ms }`).
* **Controls:** `pause`, `resume`, `skip`, `interrupt` (queued kept or
  discarded per `interrupt_disposition`), `cancel {delivery}`,
  `cancel_all`. `replay` is unsupported (`delivery.control_unsupported`):
  audio is not retained. No seek, volume, ducking or mixing.
* **Corrections.** `utterance {key, revision}`: a higher revision
  supersedes the key's live deliveries atomically; an equal or lower one
  is `delivery.stale`, so a correction plays at most once.
  `completed_correction` decides whether a correction of a completed
  utterance plays.
* **Chunks.** In order only. Duplicates are rejected and counted. A gap,
  a malformed chunk or a chunk in another format fails the delivery.
  Synthesis is retried (`max_synthesis_attempts`) only before any chunk
  arrived. A chunk timeout fails the delivery; a provider that stays stuck
  fails the output (`delivery.provider_hung`).
* **Deadlines** (`deadline_ms`) expire deliveries that have not started.
* **Bounds.** `max_queued`, `max_buffered_ms`, `reorder_window`, a 4-chunk
  hand-off, a 64-request inbox, at most `delivery.max_outputs` outputs
  (engine setting, default 8, up to 256), 16 rejection events per
  delivery, bounded latency reservoirs. Overflow is a rejection or
  backpressure, never a silent drop.
* **Devices.** A reroute or default-device divergence is reported
  (`OutputDeviceChanged`) and playback continues; an invalidated or failed
  stream fails the live deliveries (`delivery.device_unavailable`) and ends
  the output. CE never restarts or replays.
* **Lifecycle.** Session close and shutdown stop outputs after
  translations and before streams close; live deliveries are cancelled.
  A stalled driver is abandoned by housekeeping. Its accepted deliveries
  then end `failed` (`delivery.internal`), before `OutputEnded`, so every
  accepted delivery still ends exactly once.
* **Intake.** `deliver_speech` waits up to `audio.operation_timeout_ms`
  for the driver to accept. When it answers `delivery.reply_timed_out`,
  the request is cancelled. It may still appear as `accepted` and then
  `ended { cancelled }`, but it never plays.

## Policy (fail closed)

| Voice | Needs |
|---|---|
| `preset` / `parametric`, no profile | a valid `CreationResult` (Phase 8 `validate`) |
| profile-based or `profile: Some` | the session's `voice_profile` consent, a `RequestContext` of the output's session, and an allowing `VoiceUseAuthorizer` |
| remote synthesizer | `allow_remote` on the output and the session's `remote_processing` consent |

* The engine has no default authorizer: profile voices are denied.
* `ce_voice::VoiceLifecycle` implements `VoiceUseAuthorizer` with the real
  Phase 8 policy (scope `create`). Phase 8 does not serve `create`, so it
  denies as `restricted`. Personalized speech is unavailable until a
  later, separately reviewed phase serves `create`.
* Withdrawing `voice_profile` consent revokes queued and playing profile
  deliveries at once; withdrawing `remote_processing` revokes everything
  on outputs with a remote synthesizer. The authorizer is re-checked every
  250 ms. Re-granting never resumes revoked work.
* A revocation also covers a request that reached the driver together
  with it, because the driver applies it after that batch's requests.

## Privacy

Request text is content: it reaches only the synthesizer and never
events, errors, observations, status or `Debug` output (tested). Audio is
dropped once written. Events carry ids, counts, durations and codes.

## Facade

```rust
let engine = Engine::builder()
    .audio_backend(backend)
    .synthesis_adapter(my_synthesizer)          // ScriptedSynthesizer in tests
    .voice_use_authorizer(lifecycle.clone())    // optional; without it profile voices are denied
    .build()?;
let writer = engine.open_playback(session, StreamRequest::playback()).await?;
let stream = writer.info().id;
engine.start_audio(stream).await?;
engine.start_speech_output(writer, None).await?; // the writer is handed back on refusal, `queue.saturated` included
let receipt = engine.deliver_speech(stream, request).await?;
engine.control_delivery(stream, DeliveryControl::Pause).await?;
engine.stop_speech_output(stream).await?;
```
