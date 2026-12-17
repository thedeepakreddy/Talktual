# Phase 9 — Speech Delivery & Playback: plan

Design: `PHASE9_ARCHITECTURE.md`, ADR-0034, ADR-0035. Progress:
`PHASE9_CHECKPOINT.md`.

## Approval gates (apply throughout)

The following need explicit owner approval:

* commit, push, merge, release and deploy;
* real TTS engines, model downloads, remote or paid APIs and credentials;
* serving the Phase 8 `create` scope.

Phase 9 changes stay **uncommitted** until the owner authorizes a commit.

## Milestones

| # | Slice | Work | Tests (evidence class) | Depends on |
|---|---|---|---|---|
| P9.0 | Reconnaissance | Repository facts, gap map, baseline `verify.sh` | baseline log | — |
| P9.1 | Design | Architecture, plan, ADR-0034/0035, checkpoint | review | P9.0 |
| P9.2 | Contracts and runtime bridge | `ce_core::delivery` (ids, config, request, chunk, state, controls, events, errors, capabilities, `VoiceUseAuthorizer`). `Command`/`CommandOutcome`/`EventPayload` variants. `LatencyMetric` variants. `PlaybackWriter::progress()`. | validation, serde and transition tests (unit) | P9.1 |
| P9.3 | Sequencing and queue | `ChunkAssembler`, bounded buffers, overflow rules | reorder, duplicate, gap, late, malformed, oversize, bounds (unit) | P9.2 |
| P9.4 | Playback core | `DeliveryController`: states, pacing, pause/resume/skip/interrupt/cancel, unsupported controls, correction and replacement, deadlines | transitions, disposition, at-most-once correction, completion only after played, residual bound, races (unit, virtual clock) | P9.3 |
| P9.5 | Output and synthesis workers | `SpeechSynthesizer`, `ScriptedSynthesizer` (faults), `OutputPort` for `PlaybackWriter`, driver and synthesis threads (supervised), the core stage, facade methods | cancel at synthesis, queue and playback; provider failure, timeout, hang and panic; device loss; reroute; format negotiation; shutdown (integration, scripted + fake backend) | P9.4 |
| P9.6 | Phase 8 integration | Policy gate at intake and per write; consent hooks; `VoiceLifecycle: VoiceUseAuthorizer` | missing, invalid, suspended and revoked authorization; queued and current revocation; real lifecycle denies `create` (integration) | P9.5 |
| P9.7 | Diagnostics and evaluation | Counters, reservoirs, redaction test, `delivery_bench` example | privacy test; synthetic measurements on the fake backend | P9.5 |
| P9.8 | Verification and handoff | `verify.sh` (+ delivery gate), MSRV, verification report, handoff | full regression | all |

## Test matrix (blueprint §12 → where)

Planned locations. Where the tests actually are, and what is not
covered, is in `PHASE9_VERIFICATION_REPORT.md` §3.

| Scenario | Unit (`ce-delivery`) | Integration (`communication-engine/tests/speech_delivery*.rs`) |
|---|---|---|
| Reorder, duplicate, gap | assembler | scripted reorder plays in order; gap fails the delivery |
| Queue saturation | controller | `delivery.queue_full` + `DeliveryRejected` |
| Cancel at synthesis, queue or playback | controller | each stage; late chunks are stale |
| Interrupt | controller (both dispositions) | interrupt mode via the facade |
| Correction replaces | controller (at most once) | utterance revisions |
| Unsupported controls | controller | `replay` → `control_unsupported` |
| Device loss, route change | — | fake backend disconnect and reroute |
| Format mismatch | intake | synthesizer rate ≠ stream rate; mono upmix |
| Provider failure, timeout | controller | scripted fail, hang, panic; bounded retry |
| Revocation | controller | consent withdrawal; scripted authorizer recheck; real lifecycle deny |
| Deadline, stale | controller | expired pending; stale generation admission |
| Shutdown | — | outputs end, threads joined |
| Diagnostics privacy | — | no request text in events or the sink |

## Gates added to `scripts/verify.sh`

The release-mode run of `ce-delivery` tests and the delivery integration
tests, plus `delivery_bench`. Cross-target `cargo check` includes
`ce-delivery`.
