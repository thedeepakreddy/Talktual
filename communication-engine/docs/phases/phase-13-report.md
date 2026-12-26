# Phase 13 report: Modalities, devices, permissions and captions

* **Status:** implemented and verified for the approved scope. **Not
  certified.** Acceptance is the owner's decision, and the Phase 15 audit
  re-examines this phase.
* **Basis:**
  * the plan, `PHASES_10_15_PLAN.md` (§4, CE-P13-R001..R008; decisions
    D-08 and A-4);
  * the decision record, ADR-0039;
  * the code and tests listed below.
* **Base:** `main` at `d821f81` (the Phase 12 merge).
* **Dependencies:** no new external crates.
  * The new workspace crate `ce-modality` depends on two workspace
    crates, `ce-core` and `ce-memory`.
  * Its dev-dependencies, `serde_json` and `uuid`, are already in the
    workspace.
  * No model, dataset, provider or native library was added.

## 1. What was built

| Part | Where |
|---|---|
| **Contracts.** The closed `ModalityKind` (`audio`, `visual_frame`, `ocr`, `captions`). `ModalityPolicy` and `ModalityLimits` have defaults and hard ceilings, and refuse unknown fields. Also: the permission state (status, side `user` or `platform`, scope, time), scoped devices (`ScopedDeviceId`, lifecycle, id stability, backend family, formats), sources and their clocks, inputs (frame references, raw OCR), the `ModalityObservation` envelope (interval aligned to the session clock, with uncertainty, data class and `SESSION_ONLY` access), captions, per-modality health, status, `ModalityEvent` (tag `modality_event`) and the stable `modality.*` codes | `crates/ce-core/src/modality.rs`; 8 commands in `command.rs`; `EventPayload::Modality` in `event.rs` |
| **Modality layer.** Pure and synchronous: no I/O, clock or runtime. Contents: one session's `Modalities`; the derived audio permission; device view from the audio catalog; Phase 2 format negotiation per scoped device; source registration and per-source ordering (gap, duplicate, reorder window, stale); alignment (monotonic stamps kept, tick clocks mapped by the Phase 11 rules); held frames bounded per source; OCR normalization (unit-square bounds, one confidence scale with semantics kept) linked to a held frame; captions from transcript revisions and speaker segments; health and the capture indicator | `crates/ce-modality/src/{modalities,permission,normalize,source,captions}.rs` |
| **Clock map reuse.** `SyncTrack` is generic over what it maps: an audio stream for memory, a modality source for Phase 13. Memory's behaviour is unchanged | `crates/ce-memory/src/sync.rs` |
| **Runtime integration.** Runs inline in the core actor, like memory, and adds no task, thread or worker. Consent changes, the housekeeping tick, the audio events (permission, streams, device catalog), transcript revisions and speaker segments feed it. Session close and shutdown stop it | `crates/communication-engine/src/runtime/core/modality.rs`, `runtime/core.rs`, `runtime/core/audio.rs` |
| **Facade.** The engine re-exports the crate as `communication_engine::modality` | `Engine::{start_modalities, stop_modalities, modality_status, register_modality_source, set_modality_source_state, report_modality_permission, submit_modality, negotiate_device_format}` |
| **Measurement** (synthetic) | `crates/ce-modality/examples/modality_bench.rs` |
| **Bridge.** `start` gains `modalities` (a `ModalityPolicy`, started before capture opens; an invalid one refuses the start). Seven `modality-*` requests are answered by `modality` messages or a non-fatal error (`bridge.no_modalities` when modalities were not asked for). `status` gains `modality`. The audio backend appears as one device with backend family `talktual-push` | `adapters/talktual-bridge` (`protocol.rs`, `lib.rs`, README) |
| **Frontend.** Engine Lab switches "Run modalities (Phase 13)" and "Show captions while they change", and the section "Phase 13 · Modalities: devices, permissions, captions, frames" (details below). The event-topic filter gains `modality` | `src/engineLab/labState.ts`, `useEngineLab.ts`, `src/pages/EnginePage.tsx` |
| **Gate.** `scripts/verify.sh` step "modalities (Phase 13)" runs `ce-modality` and `modality_runtime` in release. `ce-modality` is added to the cross-target and wasm checks | `scripts/verify.sh` |

The Engine Lab section shows:

* the capture indicator (`role="status"`);
* each modality's health and permission (you / platform);
* devices by session id, never by name;
* sources;
* a simulated camera that sends frame descriptions only, never pixels.
  You can allow, deny, unplug, fail and reconnect it, and repeat a frame;
* a text reader whose text you type, standing in for OCR;
* a 16 kHz mono negotiation;
* refusals, gaps, frames, text read and captions (with speaker names when
  the conversation runs).

## 2. Requirements

| ID | Status | Evidence |
|---|---|---|
| CE-P13-R001: canonical envelope; only enabled, approved modalities; typed errors | verified | ce-core: `unapproved_modalities_cannot_be_expressed`, `a_policy_names_what_it_enables_and_nothing_is_implied`, `contracts_keep_their_wire_shape`. ce-modality: `the_policy_names_exactly_what_runs`, `status_events_and_inputs_round_trip` (unknown kinds and fields refused). Runtime: `modalities_are_opt_in_typed_and_one_generation_at_a_time`. Bridge: a request without modalities answers `bridge.no_modalities`; an empty policy refuses the start (`modality.invalid_policy`) |
| CE-P13-R002: `VisualFrameRef` and `OcrResult`; OCR is a hypothesis with confidence and source frame; seam only | verified, **seam only** | `a_frame_is_a_reference_with_metadata_only`, `frames_outside_the_declared_capabilities_are_refused`, `ocr_results_are_normalized_hypotheses_about_a_held_frame`, `bounds_scale_and_language_are_made_canonical`, `what_does_not_fit_the_frame_or_the_bounds_is_refused`. Runtime: `visual_frames_need_both_permissions_and_ocr_reads_held_frames_only`. Bridge: two OCR results, one with a declared confidence and one without (null stays null). **No OCR implementation ships (D-08, A-4)** |
| CE-P13-R003: devices from the existing enumeration; scoped ids; negotiation; connect and disconnect | verified on the **fake backend** | `the_device_view_has_scoped_ids_no_names_and_follows_the_catalog`, `the_device_view_is_bounded`. Runtime: `the_device_view_follows_hotplug_without_names` (unplug, replug under the same scoped id, negotiation, `modality.unknown_device` and `modality.source_unavailable`). Bridge: one `talktual-push` device; 16 kHz mono negotiates to `f32` delivered from `i16` at the device |
| CE-P13-R004: permission lifecycle with source, time and scope; revocation stops capture through the existing gate | verified | `audio_permission_is_derived_and_cannot_be_set`, `no_frame_is_accepted_before_both_sides_grant_it`, `losing_permission_or_the_source_releases_held_frames_at_once`. Runtime: `audio_permission_and_the_capture_indicator_follow_consent_platform_and_streams` (no consent: blocked; a platform revocation is stopped by the Phase 2 gate and reported), and the revocation step of the visual runtime test. Bridge: an audio report is refused (`modality.derived_permission`); frames are refused until both sides grant |
| CE-P13-R005: aligned through the P11 `SyncMap`; gaps never synthesized | verified, **limited** | `monotonic_stamps_are_kept_and_tick_clocks_are_mapped_with_uncertainty`, `a_restarted_source_clock_starts_a_new_map`, `gaps_duplicates_and_late_inputs_are_reported_not_synthesized`, `gaps_duplicates_and_late_inputs_are_told_apart`, `the_window_bounds_what_is_remembered`, `captions_without_timing_are_unaligned_not_guessed`. Bridge: a repeated frame is a `duplicate`. **Limitation:** the map is never extrapolated, so a live tick-clock source that stamps only now and then gets times for its stamped instants, not for every frame (§3, ADR-0039) |
| CE-P13-R006: captions from conversation and transcript; preferences; no bypass of consent | verified | `captions_follow_transcript_revisions`, `captions_without_partials_show_finals_and_withdraw_cancelled_utterances`, `captions_name_a_speaker_only_when_asked_and_agreed`, `captions_keep_a_bounded_number_of_utterances`. Runtime: `captions_follow_live_recognition_as_content` (scripted recognizer; captions are `Content`). Captions are built only from the session's own transcript, so no capture means no caption |
| CE-P13-R007: a failed modality degrades alone; degraded state explicit | verified | `one_failing_modality_never_stops_another`, `audio_health_distinguishes_lost_devices_and_failed_streams`, `held_frames_are_bounded_by_the_policy`, `sources_are_validated_and_bounded`. Runtime: `sessions_are_isolated_and_closing_or_shutdown_ends_them`, `a_stop_ends_the_indicator_and_leaves_the_audio_stream_to_the_host`. Bridge: when the audio stream ends, audio goes `idle`, the camera keeps capturing (`capturing [visual_frame]`) and the final caption still arrives. The Lab's unplug, fail, reconnect and deny buttons are pinned by the page test (the exact messages sent, in the shapes the bridge's protocol test parses), not by a bridge run |
| CE-P13-R008: frontend captions, device and permission state; Lens stays honest | verified in the Engine Lab with the scripted recognizer, **limited** | Bridge test `modalities_report_devices_permissions_captions_and_frames`; its messages are the Lab fixture `src/engineLab/__fixtures__/bridge-modality-session.jsonl`. Lab: 4 reducer tests ("folds health, the indicator, devices, permissions, sources, frames, text and captions"; "keeps text read and captions out of the log, and never shows a device name"; "shows a visual source blocked until both answers are in"; "ends the indicator on stop, starts a new generation empty and keeps sessions without modalities empty") and the page test "starts modalities when asked, drives the simulated camera and reader, and shows captions" (off by default; the exact messages sent). The Lens page is unchanged and still says it cannot read text from the camera. **Limitations:** the real sherpa model path was not run, and no real camera exists |

Privacy pins (cross-cutting):

* Memory records no modality event: `modality_events_are_never_recorded`
  in ce-memory.
* The Lab's event log carries counts only, never OCR text or caption
  text.
* No status or event carries a device name or backend key.

## 3. Measurements (synthetic; this machine)

The command is `cargo run --release -p ce-modality --example modality_bench`.
It runs one session with every modality enabled and the default limits (64
held frames per source, 64 caption utterances), 20 000 inputs per row, and
drains events outside the timed region.

| What | Mean | p99 |
|---|---|---|
| Frame reference, monotonic clock, held frames full (each frame releases the oldest) | 0.24 µs | 0.39 µs |
| OCR result about the newest held frame (normalize and link) | 0.32 µs | 0.51 µs |
| Frame reference, 90 kHz ticks, both ends stamped (calibrates and maps; 0 unaligned) | 0.36 µs | 0.51 µs |
| Frame reference, 90 kHz ticks, stamped once a second (20 000 of 20 000 with an unaligned end) | 0.25 µs | 0.39 µs |
| Caption from a transcript revision (3 partials and a final per utterance) | 0.38 µs | 0.63 µs |
| Status snapshot (4 sources); 3 407 bytes as JSON | 0.37 µs | 0.70 µs |

The single worst samples were 11 to 34 µs, which looks like scheduler
noise on a shared machine.

The fourth row shows the R005 limitation in numbers. A live frame always
arrives after the newest calibration point, and the map is never
extrapolated, so frames between stamps stay unaligned. A host that needs
every frame placed stamps both ends of each frame (row 3) or uses the
monotonic clock (row 1).

These numbers describe this code on synthetic input on this machine. They
are not a claim about real cameras, OCR engines or devices.

## 4. Verification

| Check | Result |
|---|---|
| `scripts/verify.sh` (full gate) | exit 0, "all gates passed": 2 090 passed / 0 failed / 14 ignored across 245 test binaries (Phase 12 merge: 1 972 / 0 / 14 across 233), including the cross-target compile checks for all five targets. The first run stopped at clippy (`assertions_on_constants` in a ce-core test). That test now checks the wire form of `SESSION_ONLY` instead, and the repeat run is the one in this row |
| MSRV `cargo +1.85.0 check --workspace --all-targets --all-features` | ok |
| `cargo deny check` (workspace) | part of `verify.sh` |
| Bridge: `fmt`, `clippy -D warnings`, `cargo test` debug and `--release` | clean; 9 passed / 0 failed / 2 ignored (the real-model tests) in each profile, plus the protocol unit test |
| Frontend: `npm run lint`, `npx vitest run`, `npm run build` | clean; 32 files, 566 tests passed (Phase 12 merge: 561); build ok (the existing chunk-size warning) |
| Engine Lab in Chromium (dev server; a stand-in socket replaying the recorded bridge session after a `start` that carries modalities) | the start message carries the policy at 1280 px and at 390 px; no sideways overflow at either width; screenshots checked by eye |

**Fixed during the check.** Without memory, the bridge closes the session
after `end`, and its modalities with it. The bridge forwards no event of a
closed session, so the Lab kept showing "Capturing now". The Lab now ends
the indicator at `end` (or `abort`) unless memory keeps the session open,
and it asks for a fresh modality status when memory does keep it open. The
health column reads "Health (last reported)" once the modalities stop. A
reducer test and the page test pin both cases.

## 5. Changes outside the engine crates

* **Bridge:**
  * the `modalities` option and the seven requests;
  * the bridge test, extended with a frame, a duplicate, a source
    failure, two OCR results and a negotiation. With
    `BRIDGE_MODALITY_SAMPLE_OUT` set, it writes the messages it saw (the
    Lab fixture);
  * `Cargo.lock` gained the `ce-modality` path crate only.
* **ce-memory:**
  * `SyncTrack` gained a type parameter, with the default being the audio
    stream, so memory's code is unchanged;
  * the classifier's documentation now names modality events, and a test
    pins that they are never recorded.

## 6. Limitations and open items

* **No OCR or camera adapter.** The engine never sees a pixel. A host, or
  a later approved adapter, supplies frame references and OCR output
  (D-08, A-4).
* **Device coverage:** the fake backend and the bridge's push backend in
  tests. The cross-target builds are compile-only. No real platform
  device was exercised.
* **Tick-clock sources** are placed only where a calibration covers them
  (§3).
* **Modality state is session-only.** Nothing is persisted or exported,
  and Phase 11 memory records no modality event.
* **The real-model end-to-end path (sherpa) was not exercised here.** The
  model is not on this machine, and downloading it needs approval.
* **Owner decisions:**
  * A-4 / D-08: whether to have an OCR adapter, which one, and where it
    runs;
  * whether captions or OCR text may ever enter Phase 11 memory (today
    they do not; captions can still be derived from recorded
    transcripts);
  * which real devices and platforms must be covered.

## 7. Handoff

* **Phase 14 (API):**
  * The modality commands, outcomes, status and events are
    serializable, with stable `modality.*` codes.
  * `ModalityAccess::SESSION_ONLY` (`persisted: false`,
    `exportable: false`) is the boundary the API must keep: no modality
    data leaves through export.
  * OCR text and captions are `Content`.
* **Phase 15 (audit):**
  * the requirement evidence is in §2 and the measurement method in §3;
  * the fault cases (revocation, disconnect, failure, malformed input,
    capacity) are covered by the tests named above.
