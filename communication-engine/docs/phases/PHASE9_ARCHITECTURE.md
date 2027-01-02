# Phase 9 — Speech Delivery & Playback: architecture

Status: **design written before implementation (Stage 1), corrected to
match the implementation**. §16 records what was built and where it
differs from the Stage 1 design; where §16 and an earlier section
disagree, §16 is authoritative. The Phase 9 PDF
blueprint is treated as a **proposal**; where this document departs from
it, the reason is given (§14).

Provenance labels used below:

* **[repo]** — a fact recovered from the repository (file paths given).
* **[proposal]** — a design choice made in Phase 9, recorded in ADR-0034 and
  ADR-0035.
* **[blueprint]** — taken from the Phase 9 blueprint and kept.

## 1. Mission and scope

Deliver synthesized speech from a Phase 8 voice-creation result through
ordered, bounded, paced and interruptible playback on CE's existing
playback streams. Delivery is wired into the Phase 7 runtime: its
supervision, generations, stale rejection, deadlines and diagnostics.

**In scope:**

* the delivery contracts, events, errors and capabilities;
* chunk sequencing;
* a bounded delivery queue;
* the playback state machine and its controls (pause, resume, skip,
  interrupt and cancel);
* correction and replacement;
* the output adapter over the existing playback stream;
* the Phase 8 policy gate and revocation;
* redacted diagnostics and measurements;
* tests.

**Out of scope:**

* a real TTS engine, model weights or downloads, and remote or paid
  providers (§13);
* UI work: the Talktual app keeps its own browser TTS;
* new audio backends;
* voice cloning;
* resampling of synthesized audio.

## 2. Repository facts (Stage 0 evidence)

| Fact | Evidence |
|---|---|
| Workspace: 10 crates. Rust edition 2024, MSRV 1.85, toolchain 1.97.0. `unsafe` is forbidden. | `Cargo.toml`, `rust-toolchain.toml` |
| Playback already exists. The host opens a playback stream with `Engine::open_playback` and gets a `PlaybackWriter`. Writes go into a bounded `PlaybackQueue` (default 64 blocks of 10 ms). A worker thread feeds a lock-free `rtrb` ring (default 250 ms) that the device callback drains. When the ring is empty, the callback outputs silence. | `ce-audio/src/io.rs`, `rt.rs`, `worker.rs`; `ce-core/src/audio/config.rs` |
| The device callback counts `played_frames` (data frames handed to the device) and `silence_frames` atomically. Neither counter is public. | `ce-audio/src/rt.rs:92-110,344-350` |
| `PlaybackWriter::try_write` never blocks. It rejects blocks larger than `block_frames` and reports a closed, revoked, invalidated or failed stream as `audio.stream_closed`. | `ce-audio/src/io.rs:323-430` |
| Device faults are already handled. Disconnects, invalidation, reroutes and default-device divergence are published as `AudioEvent`s. A failed stream is terminal until closed, and CE never restarts a stream itself. | `ce-core/src/audio/event.rs`, `runtime/core/audio.rs` |
| The cpal adapter (`cpal` feature, ADR-0010) is the only real backend. Tests use `ce-testkit::FakeAudioBackend`. Its `Manual` driver plays exactly the frames a test ticks and records them. | `ce-audio/src/cpal_backend.rs`, `ce-testkit/src/fake_audio.rs` |
| The Phase 7 runtime has a single control-plane task (`Core`) with an unbiased data `select!` (ADR-0033). It supervises one worker thread per stream and stage, with a heartbeat, abandonment and `catch_unwind`. Worker signals are tagged with generations from one engine-wide `GenerationCounter` and admitted by `ce_orchestrate::admit` (ADR-0031). Latency reservoirs are bounded (`ce_orchestrate::Reservoir`). | `runtime/core.rs`, `runtime/core/pipeline.rs:56-82,275,386`, `ce-orchestrate/src/epoch.rs`, `latency.rs` |
| Session close stops stages in order: recognition, then semantics, then translation, then analysis, and only then closes the streams. Shutdown closes every session. | `runtime/core.rs:1283-1320,1411-1460` |
| Phase 8 provides `CreationResult`, `VoiceCreationConfig`, `CreationMode` and `ArtifactRef` as **contracts only**. No creator implementation exists. | `ce-core/src/voice/creation.rs` (module docs), Phase 8 closure |
| Phase 8 policy is default deny. The lifecycle serves `enroll`, `read_profile`, `extract_representation`, `modify_profile`, `delete` and `compare`. Every other scope, **`create` included**, is denied as `restricted`. | `ce-voice/src/lifecycle/policy.rs:47-62,100` |
| `ConsentPurpose::VoiceProfile` is a session consent. Withdrawing it erases the session's live grants (A-1, owner decision B). | `ce-core/src/privacy.rs:123-134`, `ce-voice/src/lifecycle/mod.rs` |
| The facade does not depend on `ce-voice`. No `EventPayload` variant carries voice data. | `communication-engine/Cargo.toml`, `ce-core/src/event.rs:86-186` |
| `ce-voice::synth` generates deterministic voice-like **test signals**. They are not speech. | `ce-voice/src/synth.rs` |
| The Talktual app speaks with its own browser TTS (`src/lib/textToSpeech.ts`) and does not use CE for playback. | `src/lib/*` |
| Baseline before Phase 9: `scripts/verify.sh`. The result is recorded in `PHASE9_CHECKPOINT.md`. | scratchpad log |

### Gap map

| Needed | Exists | Gap, and the Phase 9 answer |
|---|---|---|
| A synthesis provider | none (contracts only) | A provider-neutral `SpeechSynthesizer` adapter trait, plus a deterministic **scripted** synthesizer with fault injection. A real TTS needs an approved engine (§13). |
| Chunk sequencing | none | `ChunkAssembler` |
| A delivery queue and scheduling | none (playback is a byte queue) | `DeliveryController` (pure) |
| Played-position feedback | private atomics | An additive `PlaybackWriter::progress()` |
| A runtime home | stage workers, generations, housekeeping | A delivery stage in `Core`, reusing all of these |
| A policy gate | Phase 8 `evaluate` (denies `create`) | A `VoiceUseAuthorizer` contract, implemented by `VoiceLifecycle` (stays default deny) |
| Events | `EventPayload` has no delivery variant | `EventPayload::Delivery(DeliveryEvent)`, operational only |

## 3. Dataflow

**Current:**

```
host ──open_playback──▶ PlaybackWriter ──try_write──▶ PlaybackQueue ─▶ worker ─▶ ring ─▶ device callback
```

**Target [proposal]:**

```
host ─open_playback─▶ PlaybackWriter ─(moved)─▶ Engine::start_speech_output(writer, cfg)
host ─deliver_speech(stream, SpeechDeliveryRequest{text, voice: CreationResult, …})─▶ Core
  Core: validate → session state → consent → VoiceUseAuthorizer (profile-based only)
        → capability/format negotiation → forward to the stream's output driver
  output driver thread (ce-delivery)               synthesis thread (ce-delivery)
    DeliveryController (pure)  ◀── chunks ───────    SpeechSynthesizer adapter (blocking)
      ChunkAssembler per delivery     bounded         one job at a time, cancellable
      bounded delivery queue
      pacing: write while (written − played) < lead
    ──try_write──▶ PlaybackWriter ─▶ existing playback path ─▶ device
    ◀─progress()── played_frames
  signals (tagged with generation) ──▶ Core: admit() ──▶ EventPayload::Delivery ──▶ subscribers
```

The UI only issues commands (`deliver_speech`, `control_delivery`, …) and
consumes events. It owns no queue, no scheduling, no provider calls and no
device lifecycle.

## 4. Components (blueprint § 4 mapped to the repository)

| Blueprint subsystem | Phase 9 home | Notes |
|---|---|---|
| SpeechDeliveryFacade | `Engine::{start_speech_output, deliver_speech, control_delivery, speech_output_status, stop_speech_output, synthesizers}` | Follows the existing facade pattern |
| DeliveryCoordinator + RuntimeBridge | `runtime/core/delivery.rs` | Generations, admission, housekeeping, session/shutdown order and consent hooks |
| SynthesisOutputAdapter | `ce_delivery::synth::{SpeechSynthesizer, SynthesisFactory}` | Blocking; runs on the synthesis thread |
| ChunkAssembler | `ce_delivery::assembler` | Pure |
| BoundedAudioQueue | inside `DeliveryController` (per-delivery buffers bounded in ms, plus a queue bounded in deliveries) | |
| PlaybackScheduler + PlaybackController | `ce_delivery::controller::DeliveryController` | Pure. One merged component: one output runs one delivery at a time. |
| AudioOutputAdapter | `ce_delivery::output::OutputPort`, implemented for `PlaybackWriter` | The device lifecycle stays in Phase 2 |
| CapabilityRegistry | `SynthesisCapabilities` (per adapter) + `SpeechOutputCapabilities` (per output) | |
| PolicyGate | `ce_delivery::policy` + `ce_core::delivery::VoiceUseAuthorizer` | |
| EventContract | `ce_core::delivery::DeliveryEvent` | |
| Diagnostics | counters + `ce_orchestrate::Reservoir` latencies in `SpeechOutputStatus`; redacted observations | |
| Testkit | `ce_delivery::scripted::ScriptedSynthesizer`, a fake `OutputPort`, `FakeAudioBackend` (`Manual`) | |

## 5. Contracts (`ce_core::delivery`) [proposal]

* **`DeliveryId`** (`dlv_…`): assigned by CE when a request is accepted.
* **`SpeechOutputConfig`**: every field is bounded and validated.
  * `synthesizer: Option<String>`
  * `lead_ms` (20..=1000, default 120): the most audio handed to the
    output ahead of the device
  * `max_queued` (1..=64, default 8 deliveries)
  * `max_buffered_ms` (100..=30 000, default 4000): assembled audio kept
    per delivery
  * `reorder_window` (0..=32, default 8 chunks)
  * `chunk_timeout_ms` (50..=60 000, default 5000)
  * `max_synthesis_attempts` (1..=3, default 1)
  * `interrupt_disposition` (`keep_queued` | `discard_queued`, default
    `keep_queued`)
  * `completed_correction` (`play` | `drop`, default `play`)
  * `progress_interval_ms` (0 = off, or 50..=10 000; default 250)
  * `allow_remote` (default false)
* **`SpeechDeliveryRequest`**:
  * `text` (1..=4000 chars; no control characters except `\n` and `\t`;
    **content**)
  * `language: Option<LanguageTag>`
  * `voice: CreationResult` (Phase 8; validated)
  * `authorization: Option<RequestContext>` (Phase 8): required when, and
    only when, the voice references a profile
  * `utterance: Option<UtteranceRef { key, revision }>`
  * `replaces: Option<DeliveryId>`
  * `mode` (`enqueue` | `interrupt`)
  * `deadline_ms: Option<u32>` (100..=600 000): the latest time playback
    may start
* **`DeliveryReceipt`** `{ delivery, position, superseded: Vec<DeliveryId> }`.
* **`AudioChunk`** (adapter → engine):
  * `sequence` (u32, from 0)
  * `sample_rate`
  * `channels`
  * `samples: Vec<f32>` (interleaved, owned; moved through the bounded
    channel; dropped after it is written)

  The engine never fabricates device timestamps. A chunk's position is the
  cumulative frame count of its delivery. Payload bound: at most 1 s of
  audio per chunk, finite values in [-1, 1].
* **`DeliveryState`** (§6) and **`DeliveryControl`**:
  * `pause`, `resume`, `skip`, `interrupt`, `cancel { delivery }`,
    `cancel_all`;
  * `replay { delivery }` exists so that capability reporting can be tested.
    It is always rejected, because CE keeps no played audio.
* **Capabilities.**
  * `SynthesisCapabilities` `{ adapter, version, locality, scripted, modes,
    sample_rates, channels, languages, max_text_chars }`.
  * `SpeechOutputCapabilities` `{ pause: soft(bound_ms), resume, skip,
    interrupt, cancel, replay: false, seek: false, volume: false, ducking:
    false, mixing: false, route_change: report_and_continue, upmix_mono }`.
* **`DeliveryEvent`** (all events are operational: no text, no audio, no
  profile data):
  * output lifecycle: `OutputStarted` (resolved format + capabilities),
    `OutputEnded`;
  * delivery intake: `DeliveryAccepted`, `DeliveryRejected` (code only);
  * synthesis and chunks: `SynthesisStarted`, `ChunkRejected` (reason),
    `ChunkGap`;
  * playback: `PlaybackStarted`, `PlaybackProgress`, `PlaybackPaused`,
    `PlaybackResumed`, `OutputStarved`;
  * terminal: `DeliveryEnded { outcome, played_ms, error }`, exactly one per
    accepted delivery;
  * environment: `OutputDeviceChanged`, `PolicyRevoked`.

  Order: an envelope's `sequence` is authoritative. Within one output,
  events are emitted in causal order by one driver thread.
* **Errors** (`delivery.*` codes on existing categories):

  | Code | Category |
  |---|---|
  | `invalid_request` | InvalidInput |
  | `policy_denied` | Unauthorized; the reason goes in the context |
  | `profile_unavailable` | Unauthorized |
  | `unsupported_capability` | CapabilityResolution |
  | `format_unsupported` | CapabilityResolution |
  | `control_unsupported` | CapabilityResolution |
  | `provider_failed` | Provider |
  | `malformed_chunk` | Provider |
  | `provider_timeout` | Timeout |
  | `deadline_exceeded` | Timeout |
  | `queue_full` | QueueSaturated |
  | `device_unavailable` | Device |
  | `playback_failed` | Device |
  | `cancelled` | Cancelled |
  | `stale` | InvalidInput |
  | `not_found` | InvalidInput |
  | `illegal_transition` | Lifecycle |
  | `internal` | Internal |

  Retryability follows the category (`Recoverability`). A fallback is never
  reported as success.

## 6. State machine [proposal]

Per delivery:

```
            ┌──────────── cancel/supersede/revoke/expire ──────────────┐
accept ─▶ Pending ──(head of output, first frame written)──▶ Playing ◀─resume─ Paused
            │                                                 │  └──pause──▶   │
            ▼                                                 ▼                ▼
       Cancelled | Superseded | Revoked | Expired | Failed   Completed | Interrupted | Skipped |
                                                             Cancelled | Superseded | Revoked | Failed
```

* **Legal transitions:**
  * `Pending → Playing | any terminal except Completed, Interrupted and
    Skipped`;
  * `Playing ↔ Paused`;
  * `Playing | Paused → any terminal except Expired`.

  Terminal states are absorbing. Anything else is rejected with
  `delivery.illegal_transition` (unit-tested).
* **Completed** only when the device has played every frame
  (`played_frames ≥ end`) and synthesis ended with no gap. It is never
  inferred from "written".
* Synthesis is tracked separately (`not_started`, `running`, `finished`,
  `failed`), because streaming synthesis overlaps playback.
* `Created` and `Validating` from the blueprint happen inside the
  `deliver_speech` call. A request that fails them is never accepted: the
  caller gets an error and a `DeliveryRejected` event.

## 7. Sequencing and bounds

* **Assembler:**
  * Expects `sequence = 0, 1, 2, …`.
  * A chunk below the next expected sequence, or already buffered, is a
    **duplicate or late** chunk: rejected, counted, and reported in an
    event.
  * A chunk within the next expected sequence plus `reorder_window` is held
    until the sequence is contiguous. Playback is **never** reordered.
  * A chunk beyond that window, or synthesis ending with missing chunks, is
    a **gap**. The delivery fails with `delivery.malformed_chunk` (gap);
    nothing is skipped silently.
  * A chunk with a wrong format, a non-finite or out-of-range sample, or an
    over-long payload is **malformed**. The delivery fails.
* **Bounds** (count, duration and memory):

  | What | Bound |
  |---|---|
  | Delivery queue | `max_queued` (+1 playing) |
  | Assembled audio per delivery | ≤ `max_buffered_ms` |
  | Out-of-order holding | ≤ `reorder_window` chunks |
  | Synthesis → driver channel | 4 chunks |
  | Synthesis jobs | `max_queued` + 1 |
  | Signals to the core | the existing bounded channel |
  | Rejection events | ≤ 16 per delivery, then counters only |
  | Latency reservoirs | 512 samples each |

* **Overflow, by path:**

  | Path | Behaviour |
  |---|---|
  | Delivery queue full | **Reject** with `delivery.queue_full` (observable) |
  | Assembled buffer full | **Backpressure**: the driver stops taking chunks, the channel fills, and the synthesis thread waits (cancellable) |
  | Output lead reached | **Backpressure** (pacing) |
  | Synthesis → core signals | The driver blocks only itself (the existing rule) |

  Nothing is dropped silently.

## 8. Scheduling, pacing and clocks

* One output (one playback stream) plays **one delivery at a time**, in
  acceptance order. Interrupting requests and corrections are the only
  exceptions.
* An output belongs to one session. Arbitration across sessions does not
  arise; outputs are independent.
* **Pacing.** The driver writes while `written − played < lead`.
  * `played` is the device-consumed frame count from `progress()`.
  * At most `lead_ms` of audio sits in the playback queue and ring. This
    bounds pause, interrupt and revocation latency at the output to
    `lead_ms` plus one block (the **residual**, which is measured).
  * The driver ticks every 5 ms with `Condvar` wake-ups. The cost of a
    small lead is underrun risk, which is reported as `OutputStarved`.
* **Clocks.** Deadlines and latencies use CE's monotonic `Clock` (injected:
  `ManualClock` in tests). Playback position comes from the device sample
  count, converted at the stream's resolved rate. No wall-clock time is
  used, and no device timestamps are invented.

## 9. Controls

| Control | Semantics |
|---|---|
| `pause` | Stop feeding the output and keep the cursor (the next unwritten frame). Audio already handed over (≤ residual) still plays. **Soft pause**, reported as `pause: soft { bound_ms }`. |
| `resume` | Continue from the cursor. Legal only from `Paused`. |
| `skip` | End the current delivery as `Skipped` and start the next. Queued deliveries are kept, and other outputs are unaffected. |
| `interrupt` | End the current delivery as `Interrupted`. Queued deliveries are **kept** or **discarded** (`Cancelled`) per `interrupt_disposition`, deterministically and in order. An `interrupt`-mode request interrupts, then plays. |
| `cancel {delivery}` | End that delivery as `Cancelled`, whatever its state. Its synthesis job is cancelled, and its late chunks are stale. |
| `cancel_all` | Cancel the current and every queued delivery. |
| `replay` | `delivery.control_unsupported`: audio is not retained (privacy, ADR-0035). |

No control is ducking, volume, seek or mixing; capabilities say `false`.

**Correction / replacement.**

* With `utterance {key, revision}`:
  * A revision at or below the highest accepted revision for that key is
    rejected as `delivery.stale`. The same corrected revision therefore
    never plays twice.
  * A higher revision **atomically** supersedes every live delivery of the
    key. Queued deliveries become `Superseded`; a playing one is cut at the
    next write (`Superseded`).
  * If the key's previous delivery already **completed**, the correction
    plays (`completed_correction = play`) or is rejected as `stale`
    (`drop`).
* `replaces: delivery` behaves the same for an explicit target.
* Superseded deliveries' synthesis jobs are cancelled, and their late
  chunks are rejected by job generation.
* Bookkeeping per key is bounded (the last 256 keys).

**Late work never revives:**

* Each synthesis job has a generation.
* Chunks and ends of a cancelled, superseded or expired job are dropped as
  stale.
* The driver's signals carry the Phase 7 worker generation, and the core
  admits only the current one.

## 10. Output adapter and devices

* `OutputPort` is the seam: `write`, `progress` (played and silence
  frames), `format` and `block_frames`. Its production implementation
  wraps the existing `PlaybackWriter`. There is no new backend and no
  backend choice.
* **Format negotiation (at `start_speech_output`).**
  * The output format is the playback stream's resolved, delivered format:
    f32, the stream rate, N channels.
  * The synthesizer must produce the stream's sample rate, or the output
    does not start (`delivery.format_unsupported`; the writer is handed
    back). CE does not resample in Phase 9. Each chunk is checked again
    (a chunk in another format fails its delivery).
  * Mono → N channels upmix is the only conversion. It is explicit and
    reported in `OutputStarted`.
* **Device loss or stream failure.**
  * `try_write` returns `audio.stream_closed`. The current and queued
    deliveries end as `Failed` with `delivery.device_unavailable`, and the
    output ends (`stream_failed`).
  * Nothing is restarted. The host may open a new stream and output.
* **Route change.**
  * `StreamRerouted` and `StreamDefaultDeviceDiverged` (Phase 2) are
    forwarded as `OutputDeviceChanged`. Playback continues on whatever
    device the backend uses.
  * CE does not restart or replay. This is the documented
    `report_and_continue` policy.
* **Stream stopped or closed by the host.**
  * A stopped stream makes no progress. Deliveries stay `Playing`, and
    `Pending` deadlines still expire.
  * Closing the stream ends the output: deliveries become `Cancelled`.

## 11. Phase 7 and Phase 8 wiring

* **Phase 7:**
  * the output driver is a supervised stage worker: heartbeat,
    `catch_unwind`, abandonment on stall, generation from the engine-wide
    counter and `admit()` on every signal;
  * session close stops outputs **after** translations (the last text
    producer) and **before** streams close;
  * shutdown stops outputs, then joins or abandons their threads within
    the shutdown deadline;
  * latency uses `Reservoir`. `LatencyMetric` gains `delivery_queue_wait`,
    `synthesis_first_chunk` and `delivery_residual` (additive).
* **Phase 8:**
  * The request carries a `CreationResult`, validated with
    `CreationResult::validate`. That check includes "transient artifacts
    only".
  * A voice that references no profile (`preset`, `parametric`) carries no
    personal voice data and needs no voice grant.
  * A `profile_based` voice, or any voice with `profile` set, needs:
    * `authorization` (a Phase 8 `RequestContext`) with the session
      matching the output's;
    * the session's `voice_profile` consent;
    * a `VoiceUseAuthorizer` decision.
  * The engine's default authorizer is **none**, so such a request is denied
    with `delivery.policy_denied` ("no voice-use authorizer is
    configured").
  * `VoiceLifecycle` implements the authorizer with the real Phase 8
    `authorize` (scope `create`, profile active). Phase 8 does not serve
    `create`, so it **denies as `restricted`**. Profile-based speech is
    therefore unavailable until a later phase serves `create`. That is the
    intended fail-closed result, not a gap papered over.
* **Rechecks.** The output driver rechecks the authorizer (no use
  counted) for every live profile-based delivery every 250 ms; a denial
  revokes that delivery.
* **Revocation behaviour** (ADR-0035):
  * When a recheck fails or `voice_profile` consent is withdrawn:
    * **queued** affected deliveries end `Revoked` and are never played;
    * a **playing** one stops at the next write. At most the residual
      (≤ `lead_ms`) already handed to the device still plays; it is
      reported and measured.
  * Withdrawing `remote_processing` does the same for every delivery of an
    output whose synthesizer is remote.
  * Withdrawing any consent never starts or resumes anything.

## 12. Privacy and diagnostics

* Request text is **content**. It goes only to the synthesizer and never
  into events, errors, observations or status.
* Events and status carry only:
  * ids, counts and durations;
  * codes;
  * the voice mode and whether the voice is scripted.

  Profile ids appear only inside the Phase 8 `RequestContext`, which is not
  echoed.
* Audio is not retained after it is written. Chunk buffers are dropped,
  and replay is unsupported.
* Observations go through the existing redaction (`Observation::redact`).
* A test asserts that no request text reaches the event stream or the
  recording sink.

## 13. Blocked items and open decisions

| # | Item | Status | Options |
|---|---|---|---|
| B-1 | A real TTS engine | **Blocked**: needs an approved engine, model files or remote API, licence review and possibly credentials | (a) a local engine adapter outside the workspace, like `ce-asr-sherpa`, after model and licence approval; (b) the platform TTS through the host shell; (c) an approved remote API with `remote_processing` consent |
| B-2 | Profile-based (personalized) delivery | **Blocked by Phase 8 policy**: `create` is not served | Serve `create` in a later phase ("Phase 8R") with its own review |
| D-1 | `completed_correction` default | Decided `play`; product may prefer `drop` | Configurable |
| D-2 | Interrupt disposition default | Decided `keep_queued` | Configurable |
| D-3 | Resampling | Deferred | Reuse `ce-speech` resampler if a provider needs it |
| D-4 | Ducking, volume, mixing | Not implemented; capabilities say so | Future output stage |
| D-5 | Automatic speaking of translations (pipeline stage) | Deferred: a product decision | A `Delivery` pipeline stage after `Translation` |

## 14. Deviations from the blueprint

* **One terminal event.** `DeliveryEnded{outcome}` replaces separate
  Interrupted, Stopped, Completed, Failed, Cancelled and DeadlineExceeded
  events. The invariant "exactly one terminal event per accepted delivery"
  is then mechanical. Outcome values cover every blueprint case.
* **Merged components.** PlaybackScheduler and PlaybackController are one
  pure `DeliveryController`, because one output plays one delivery at a
  time.
* **No new platform, backend or event bus.** Delivery rides on the
  Phase 2 playback stream and the Phase 1 event bus.
* **`Created` and `Validating` are not externally visible states** (§6).
* **Pause is soft** and bounded by `lead_ms`. A precise hardware pause is
  not implemented, and capabilities report this.
* **Duck is not offered.** Interrupt stops.

## 15. Risk register

| Risk | Mitigation |
|---|---|
| Underruns with a small lead on loaded hosts | Configurable `lead_ms`; starvation measured and reported |
| A hung provider blocks synthesis | Chunk timeout fails the delivery. A still-hung thread fails the output (`provider_hung`) and is abandoned. Its outputs are stale. |
| Users read a scripted voice as real speech | `scripted` flag in capabilities and events; docs |
| Profile-based voice misuse | Fail closed by default; the real Phase 8 policy denies `create` |
| Driver thread panic | `catch_unwind`: output `Failed`, every delivery ends, the core is informed |
| Pacing timing in CI | Tests drive playback by frames (`Manual` backend) and never assert wall-clock timing |

## 16. As built (Phase 9 implementation)

Where the implementation differs from, or adds to, §1–§15:

* **Crates.** Contracts in `ce-core/src/delivery/` (`model.rs`,
  `config.rs`, codes); the new crate `ce-delivery` (assembler, pure
  controller, synthesizer boundary, scripted synthesizer, output seam,
  worker threads); the runtime stage
  `communication-engine/src/runtime/core/delivery.rs`; the Phase 8
  bridge `impl VoiceUseAuthorizer for VoiceLifecycle` in
  `ce-voice/src/lifecycle/profiles.rs`. `ce-audio` gained
  `PlaybackWriter::progress()` and `is_open()` (additive).
* **Sequencing between deliveries.** The next delivery starts only after
  the previous one has **completed** (all of its frames played) or ended.
  Two deliveries never share the device.
* **Synthesis is scheduled in play order, with preemption.** One
  synthesis job runs at a time, for the first delivery in play order that
  needs one. When a delivery is inserted ahead of one whose job is
  running (an interrupting request or a correction), that job is
  cancelled. The delivery behind is reset (buffer and assembler cleared,
  attempt not counted), and synthesis restarts when its turn comes
  (counter `synthesis_preemptions`). This removed a deadlock found by a
  test: a correction at the head could wait forever behind a
  backpressured later job.
* **Controls before promotion.** `pause`, `resume` and `skip` apply to the
  queue head when nothing has started playing yet.
* **Delivery is not a pipeline stage.** It acts on playback streams, which
  pipelines do not cover, so `StageKind` is unchanged. The output reuses
  the engine-wide generation counter, `tagged_sender`, `admit()` and the
  abandoned-worker budget (`admit_worker_start_named("delivery")`). A
  stale delivery event is counted (`stale_outputs_rejected`) and logged,
  but no `StaleOutputRejected` orchestration event is published (that
  event names a `StageKind`).
* **One engine setting.** `SpeechOutputConfig` is passed per output
  (default when omitted). The number of outputs is bounded by
  `delivery.max_outputs` (1..=256, default 8; it was the constant
  `MAX_SPEECH_OUTPUTS = 8` until the lean launch's load measurement showed
  a server with many listeners needs more).
* **Start failures return the writer.** `Engine::start_speech_output`
  returns `StartSpeechOutputError { error, writer }`; the writer is
  handed back whenever the output did not consume it (every policy,
  format and capacity refusal).
* **Waiting on an output.** While the core waits for an output's reply
  (bounded by `audio.operation_timeout`), it keeps processing delivery
  events, so a driver blocked on a full event channel always makes
  progress.
* **Stalled driver.** Housekeeping abandons a driver whose heartbeat is
  older than 2 s. The core then publishes `OutputEnded { failed }` on its
  behalf, with the **last status it obtained** (start, query, control or
  health), which may be stale. That case is not exercised by an engine
  test (only the hung *synthesizer* path is, in `ce-delivery`).
* **Hung synthesizer at shutdown.** The driver waits up to 200 ms for its
  synthesis thread, then detaches it. A provider that never returns
  therefore leaves one detached thread until it returns. Its output is
  stale and is never played.
* **Health.** `RuntimeHealth.speech_outputs` (statuses) and four metrics
  (`speech_outputs_started`, `deliveries_accepted`,
  `deliveries_rejected`, `speech_output_failures`) were added with
  `#[serde(default)]`.
* **Real lifecycle in the engine tests.** The engine tests use a test
  authorizer. The real `VoiceLifecycle` decision (always `restricted`) is
  tested in `ce-voice`. Both sides meet only through the
  `VoiceUseAuthorizer` trait.

