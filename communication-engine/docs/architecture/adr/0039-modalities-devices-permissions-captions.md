# ADR-0039 — Modalities, devices, permissions and captions

Status: Accepted (Phase 13) · Date: 2026-12-26

## Context

Up to Phase 12 the engine had one input, audio, with its devices, its
capture gate (`Capture` consent and the platform permission, Phase 2) and
its recognition, conversation and memory layers above it. The
specification (CE-P13-R001..R008) asks for:

* a closed set of approved modalities with one envelope for every
  observation; anything not enabled is refused with a typed error;
* visual frame references and OCR results, where OCR output is a
  hypothesis about a source frame;
* devices with scoped ids, format negotiation and hot-plug, from the
  existing enumeration;
* a permission lifecycle with source, time and scope, where revocation
  stops capture through the existing gate;
* alignment through the Phase 11 clock map, with gaps never synthesized;
* captions from the conversation and transcript, under user preferences,
  without a way round consent;
* per-modality health, so that one failure leaves the rest running.

Constraints: no new provider, model, dataset or native library (no OCR
ships, plan D-08 and owner item A-4); no pixel or image handling in the
engine; no persistence; nothing invented about devices or thresholds.

## Decision

### Opt-in, per session

Nothing in this ADR acts until the host calls `start_modalities(session,
ModalityPolicy)`. The policy names the enabled kinds, caption preferences
and bounds. Without it every Phase 1–12 path behaves exactly as before and
no `modality.*` event is published.

* The approved set is the closed enum `ModalityKind { Audio, VisualFrame,
  Ocr, Captions }`. Another kind cannot be expressed.
* A policy with nothing enabled, with OCR but no visual frames, with
  caption preferences and no captions (or the reverse), or with a bound
  over its ceiling is refused (`modality.invalid_policy`).
* Each start is a new generation; one generation per session at a time
  (`modality.already_started`); a stop ends it (`modality.not_found`
  afterwards).

### Parts

* **`ce-core::modality`**: the contracts. Kinds, policy and limits
  (defaults and hard ceilings), permission state, scoped devices,
  sources, inputs, observations, captions, health, status, events and the
  stable error codes.
* **`ce-modality`**: pure and synchronous: no I/O, clock or runtime.
  `Modalities` holds one session's state; `permission`, `normalize`,
  sources, captions.
* **`runtime/core/modality.rs`**: inline in the core actor, like memory.
  It feeds `Modalities` from what the core already has and publishes what
  it emits. It adds no task, thread, worker or supervisor.

### Audio wraps the existing path

* **Permission is derived, never set.** The user side is `Capture`
  consent, the platform side the platform permission, computed by
  `ce_modality::permission::audio_permission` from the same inputs as
  the Phase 2 gate, so the two can never disagree. A host report for
  audio is refused (`modality.derived_permission`). Consent updates and
  the housekeeping tick (consent ages) refresh it; platform changes
  arrive as the existing audio events.
* **Revocation uses the existing gate.** Withdrawing consent or a platform
  denial stops capture through Phase 2's enforcement; this layer reports
  it (`PermissionChanged`, `Health::Blocked`, `Capturing` without audio)
  and adds no second way to stop a stream.
* **Devices** come from the audio device catalog: input devices only,
  under a `ScopedDeviceId` allocated per session in order of first sight
  and kept across disconnect and reconnect. The status and events carry
  formats, lifecycle (`Connected`, `Disconnected`, `Failed`), how stable
  the id is and the backend family (`fake`, `talktual-push`, …); never a
  device name or backend key. The view is bounded (`MAX_DEVICES`).
* **Format negotiation** reuses the Phase 2 rules for the device behind a
  scoped id; an unknown id is `modality.unknown_device`, a disconnected one
  `modality.source_unavailable`.
* **Health**: `Blocked` without permission; `Active` while a capture stream
  of the session runs; otherwise `Degraded` (`DeviceLost` for an
  invalidated stream, `StreamFailed` for a failed one) while such a stream
  is still open, and `Idle` when none is.
* **Without an audio backend** the audio modality is refused
  (`modality.unsupported`); the others still start.

### Visual frames: references, not pixels

The engine never receives an image. A host registers a visual source with
its clock and declared capabilities (formats, maximum size) and submits
frame references: interval, size, format and an optional integrity value.
They are `Operational` metadata. The source gets a scoped device id.

* **Permission** is reported by the host per side (`User`, `Platform`) and
  scope (`Session`, `Source`), with its time. Both sides must be granted;
  until then frames are refused (`modality.permission_not_granted`).
  Revocation, denial or a source disconnect refuses the next frame and
  releases every frame held for OCR at once.
* **Validation**: a zero size, a size over the declared maximum or an
  undeclared format is `modality.format_mismatch`; an interval that ends
  before it starts, a missing stamp for the source's clock, a malformed
  integrity value or revision is `modality.invalid_input`; a source over
  its bound is `modality.capacity`.

### OCR: a hypothesis about a held frame

No OCR capability ships (D-08, A-4). `submit_modality` with an OCR source
is the adapter seam: a host or later adapter submits native output
(`RawOcr`: regions in pixels, a declared confidence scale and semantics).
`normalize` turns it into `OcrResult`: regions in the unit square,
confidence on one scale with its semantics kept, languages kept as given.
It names its source frame, which must still be held
(`modality.unknown_frame` otherwise). Held frames are bounded per source;
the oldest are released first. OCR text is `Content`.

### One envelope, aligned, ordered

Every accepted input becomes a `ModalityObservation`: source, sequence,
item and revision, its interval on the session's monotonic clock with an
alignment status and uncertainty, its data class and session-only access
(`ModalityAccess::SESSION_ONLY`: not persisted, not exportable).

* **Alignment** keeps monotonic stamps as given. A source tick clock is
  mapped with the Phase 11 clock-map rules (`ce_memory::sync::SyncTrack`):
  only inside a calibrated segment, with its uncertainty. A time no
  segment covers is `Unaligned` with no time; nothing is extrapolated. A
  clock restart is declared as a discontinuity and opens a new segment.
  The consequence for live sources: a frame arriving after the newest
  calibration point lies outside every segment, so a tick-clock source
  that stamps only now and then gets times for its stamped instants (and
  for late frames inside a segment), not for every frame. A host that
  needs every frame placed stamps both ends of each frame, or uses the
  monotonic clock (measured in `examples/modality_bench.rs`).
* **Order** is per source: a gap is reported once (`Gap`, from first to
  last missing sequence) and never filled; a duplicate is ignored
  (`Duplicate` outcome); a late input inside `SEQUENCE_WINDOW` is accepted
  as reordered; an older one is refused (`modality.stale`). An item's
  revisions only move forward.

### Captions: accessibility output from what the session already has

Captions are built from the session's own transcript revisions and, when
the user asks for speakers and a conversation runs, its speaker segments.
They are never a new capture, so they are subject to the same consent:
no capture, no transcript, no caption.

* Preferences: `partials` (publish partial revisions or only finals) and
  `speakers` (attach the speaker label from the conversation).
* Each caption keeps its stream and utterance, its revision and status
  (`Partial`, `Final`, `Abandoned`), its interval aligned to the session
  clock; captions are `Content`.
* Bounded (`max_caption_utterances`): beyond it the oldest utterance is
  forgotten, and later revisions of a forgotten utterance are ignored
  rather than restarting it.

### Health is per modality

Each enabled modality has its own `ModalityHealth` (`Idle`, `Active`,
`Degraded { reason }`, `Blocked { permission }`); a change is a `Health`
event. Visual frames and OCR follow their sources (`Failed` or
`Disconnected` sources degrade them, missing permission blocks visual
frames); captions are `Active` once one is published and `Idle` before.
A visual source failing or an OCR result refused changes only that
modality; audio, recognition, conversation and memory carry on.
`Capturing` is the capture indicator: the modalities that are capturing
now (audio while a stream runs, visual frames while a granted source is
connected). The status carries it too.

### Lifecycle and privacy

* `stop_modalities`, closing the session or shutting down end the
  generation (`Stopped { Requested | SessionClosed | Shutdown }`) and
  release every held frame, caption and mapping. Nothing is written
  anywhere. After `Stopped` the generation sends no more `Capturing` or
  `Health` events: a host ends its indicator there. The audio stream is
  the session's, not the modalities', so it runs until the host stops
  it as before.
* Data classes: OCR results and captions `Content`; everything else
  (frame references, devices, permissions, health, gaps) `Operational`.
* No device names, backend keys or pixels leave the engine.

### Public API

The facade gains `start_modalities`, `stop_modalities`, `modality_status`,
`register_modality_source`, `set_modality_source_state`,
`report_modality_permission`, `submit_modality` and
`negotiate_device_format`, as commands through the core like every other
operation. Errors use the stable `modality.*` codes.

## Talktual bridge

The Engine Lab reaches this layer through the bridge (`adapters/talktual-bridge`):
`modalities` in `start` is the policy, and seven `modality-*` requests map
onto the facade one to one (see the bridge README). The bridge's audio
backend appears as one input device with backend family `talktual-push`.
Without Phase 11 memory the bridge closes the session after `end`, which
stops the modalities with it (`SessionClosed`); the bridge does not
forward that last event, so the Lab ends its capture indicator at `end`.

## Consequences

* A host can show a capture indicator, device and permission state and
  captions from the engine, and can feed visual metadata and OCR output
  through one validated, aligned envelope.
* Audio permission can only be changed where it always was: consent and
  the platform.
* Real OCR, camera capture and screen capture stay host-side or a later,
  owner-approved adapter (A-4). This ADR adds no capability and no claim
  about OCR quality, device coverage or accessibility certification.

## Not decided here (owner)

* A-4 / D-08: whether and which OCR adapter, and where it runs.
* Whether captions or OCR text may ever be retained by Phase 11 memory:
  today memory's classifier records no modality event (`classify` returns
  `None`, pinned by a ce-memory test); captions remain derivable from the
  recorded transcripts.
* Device coverage on real platforms: only the fake backend and
  compile-only cross-target checks are evidence.
