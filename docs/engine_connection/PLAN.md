# Engine connection — plan and checkpoint

Goal (owner, 2026-12-31): the Communication Engine is connected to every
point of the Talktual front end and works end to end.

## Owner decisions

* **Where the engine runs:** on the server, next to the signaling server.
  Every user's browser goes through it. Claude builds it and the deploy
  setup; the owner runs the deploy.
* **Real translation and voice:** engine adapters that call Talktual's own
  services (`/api/translate`: Gemini, DeepL or MyMemory; `/api/tts`:
  ElevenLabs PCM). All 31 languages keep working. No model downloads.

## Architecture

```
browser (Talktual)                 talktual-bridge (server)            signaling-server
 mic ── PCM16 ──────────────────▶  CE capture stream
 Web Speech text ── heard ──────▶  host recognizer (endpoint = phrase)
                                   ├─ Phase 5 meaning, Phase 7 pipeline
                                   ├─ Phase 6 translation ── services ─▶ POST /api/translate
 ◀── translated (text) ──────────  │
                                   ├─ Phase 10 speakers, 11 memory
 ◀── audio frames (PCM 24 kHz) ──  Phase 9 delivery ─── services ───▶ POST /api/tts (pcm)
```

* **Recognition:** the browser's recognizer (all languages, live partials)
  feeds the engine through a *host recognizer* adapter. Each recognizer
  final is an adapter endpoint, so a phrase becomes an engine utterance the
  moment the browser finalizes it. Engine recognition (sherpa, English)
  still works when the model is installed.
* **Translation:** engine Phase 6 on that stream, adapter
  `talktual.services` → `/api/translate`. The engine owns revisions,
  withdrawals, budgets, fallback (phrasebook) and routing.
* **Speech:** engine Phase 9 delivery, synthesizer `talktual.services` →
  `/api/tts` PCM, played in the browser from the bridge's audio frames.
  Without an ElevenLabs key the engine reports speech unavailable and the
  browser voice is used, labelled.
* **Fallback:** when the engine cannot be reached, Talktual keeps its own
  pipeline and says so (no silent switch).

## Slices

| # | Slice | Status |
|---|---|---|
| E1 | Bridge: services translator, services synthesizer, host recognizer; `--services` flag | in progress |
| E2 | Bridge protocol: `recognizer: "host"`, `heard`, `translated`; tests with a stub server | |
| E3 | Front end: engine link; calls and AIR route recognition, translation and speech through the engine | |
| E4 | Front end: status, fallback, Settings shows the engine | |
| E5 | Server deploy: container for the bridge, origins, health; docs | |
| E6 | Verification: Rust tests, unit tests, browser e2e with the real bridge (scripted recognizer) | |

## Limits (stated, not hidden)

* Memory (Phase 11) never outlasts an engine session, so there is no
  history across calls; Rewind stays out of the app.
* Voice match / Phase 8 profile voices stay blocked by Phase 8 policy.
* Lens (camera) needs OCR, which the engine does not have.
