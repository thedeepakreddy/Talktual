# Engine connection: plan and status

Goal (owner, 2026-12-31): the Communication Engine is connected to every
point of the Talktual front end and works end to end.

## Owner decisions

* **Where the engine runs:** on the server, next to the signaling server.
  Every user's browser goes through it. Claude built it and the deploy
  setup; the owner runs the deploy.
* **Real translation and voice:** engine adapters that call Talktual's own
  services (`/api/translate`: Gemini, DeepL or MyMemory; `/api/tts`:
  ElevenLabs PCM). All 31 languages keep working. No model downloads, no new
  keys. Decision record: [ADR-services-http.md](ADR-services-http.md).

## Architecture

```
browser (Talktual)                 server (one service)
                                   ┌───────────────────────────────────────────────┐
 Web Speech (any language)         │ signaling-server :PORT                         │
   └ phrase ── wss /engine ───────▶│  /engine ── pass-through ──▶ talktual-bridge   │
                                   │                              (127.0.0.1 only)  │
                                   │   engine: talktual.host-text recognizer        │
                                   │     → utterances, revisions (Phase 4)          │
                                   │     → translation (Phase 6) ─ talktual.services ─▶ POST /api/translate
 ◀── translated ───────────────────│                                                │
 ◀── audio frames (24 kHz) ────────│   speech output (Phase 9) ── talktual.services ─▶ POST /api/tts
                                   └───────────────────────────────────────────────┘
```

* Both service adapters are `Remote`: the engine refuses them unless the
  client allowed remote processing. Talktual asks for it only on its cloud
  path; in "On-device only" mode the engine is never contacted.
* Rate limits: the bridge counts each client's paid requests with the
  server's budget; the server does not count the bridge's loopback requests
  again (`ENGINE_BRIDGE`).
* If the engine cannot be reached, Talktual uses the server directly and
  Settings › About says so. An answer from the engine (including "no
  translation") is never silently replaced.

## What runs through the engine now

| Front-end point | Through the engine | Notes |
|---|---|---|
| Call: my phrases → translation | **Yes** | engine text session per language pair |
| Call: peer's phrases → spoken | **Yes** | engine speech output, server voice |
| AIR: room phrases → translation and speech | **Yes** | same paths |
| Typed messages | **Yes** | same translation path |
| Live captions (peer's interim text) | Yes, when offered | same function; offered only with Gemini/DeepL |
| Speech recognition | Browser (Web Speech), text fed to the engine | engine's own recognizer is English-only (sherpa); kept for the Engine Lab |
| Voice hints (VoiceMirror, off by default) | No: direct path | engine voice is the server's preset |
| On-device mode | No (by design) | nothing leaves the device |
| Memory / Rewind (Phase 11) | Not in the app | engine memory lives only as long as one engine session |
| Lens (camera) | Not in the app | needs OCR, which the engine does not have |
| Profile voices (Phase 8) | Not in the app | blocked by Phase 8 policy |

## Security of the public engine

* The bridge listens on 127.0.0.1 only. Browsers reach it through the
  server's `/engine`, which forwards only the engine protocol (always path
  `/`): the bridge's `/api/v1` and its local principal are not reachable
  from outside.
* With `ALLOWED_ORIGINS` set, `/engine` refuses other sites and clients
  without an `Origin` (scripts). The bridge checks the origin again.
* Per client address: `RATE_LIMIT_PER_MINUTE` counts translated phrases
  and voice requests; at most `ENGINE_MAX_CONNECTIONS_PER_CLIENT` (default
  24) open engine connections, then 429. One browser uses at most five.
  The engine itself holds at most 64 sessions.

## Slices

| # | Slice | Status |
|---|---|---|
| E1 | Bridge: services translator, services synthesizer, host-text recognizer; flags | done (`tests/services.rs`, 9 tests) |
| E2 | Bridge protocol: `input: "text"`, `text`, `translated`, `untranslated`, `speech-say.lang` | done |
| E3 | Front end: `src/lib/engineLink.ts`; translation and voice go through it | done (14 unit tests) |
| E4 | Front end: fallback, Settings status | done |
| E5 | Server `/engine` pass-through; `deploy/engine` (Dockerfile, start script) | done; start script run locally; image not built here (no Docker daemon in this environment) |
| E6 | Browser e2e with the real server and bridge (`e2e/engine.mjs`, 7 steps) | done |
| E7 | Hardening: Origin required at `/engine`, connections per client capped | done (server and bridge tests) |
| E8 | CI: `web.yml` (type-check, unit, server, build); `bridge` job (bridge tests with the real adapter, then `e2e/engine.mjs`) | done; first GitHub run green on `5f2f9d4` (all 8 jobs) |

## Deploy (owner)

1. Render: **New + → Blueprint**, pick this repository; `render.yaml`
   describes the service. Elsewhere: one Docker web service from this
   repository, Dockerfile `deploy/engine/Dockerfile`, build context the
   repository root.
2. Environment: `ALLOWED_ORIGINS` (the frontend origin, required for the
   engine), `RATE_LIMIT_PER_MINUTE`, `TRUST_PROXY=1`, and the provider keys as
   today (`GEMINI_API_KEY`/`DEEPL_API_KEY`, `ELEVENLABS_API_KEY`).
   `TTS_SAMPLE_RATE` must stay 24000 (the default).
3. Point the frontend's `VITE_SIGNALING_URL` at this service (as today) and
   rebuild it. Settings › About then shows the engine.
