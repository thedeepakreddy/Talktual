# Talktual

Talktual is a peer-to-peer walkie-talkie that translates as you speak. Two people pick their own language, hold a push-to-talk button, and each hears the other in their own language — no shared language, no menus, no per-message setup.

Each side chooses from 31 languages independently, on the call screen, and can switch mid-conversation: the change is announced over the live data channel, so the other person's next sentence arrives already retargeted without reconnecting.

**Platform plan (proposal, 2027-01-02):** the end-to-end architecture for the full product (own models, layered engine, 100,000+ users at once, Rust first) is in [docs/platform/](docs/platform/00-README.md). It is a plan awaiting the owner's decisions, not a description of what is built.

## How it stays fast

The naive version of this app records the whole push, uploads it, transcribes it, translates it, synthesizes it, and only then plays anything. Every stage is serial and none of it starts until the speaker lets go, which lands somewhere north of three seconds of silence per turn.

Talktual moves the work *underneath* the push instead:

1. **Transcription happens while you hold the button.** The Web Speech API streams interim text continuously and finalizes each phrase at natural pauses. A long sentence becomes several segments.
2. **Each finalized segment is translated and sent immediately** — while the speaker is still talking. On a multi-sentence turn the listener starts hearing the translation before the speaker has finished.
3. **Speech synthesis streams.** The server requests raw PCM from ElevenLabs' streaming endpoint and pipes it straight through; the browser schedules each chunk onto the audio clock as it arrives, so playback begins on the first chunk rather than the last.
4. **Text travels over a WebRTC data channel**, peer to peer, skipping a server round trip.

What's left after release is a translation call plus time-to-first-audio, typically a few hundred milliseconds with a fast translation provider configured.

The listener also sees a live caption of the speaker's interim text as it's produced, which covers the remaining delay with something to read.

## Architecture

### Frontend (React + Vite)

- **`lib/speechToText.ts`** — streaming recognition via Web Speech, with phrase segmentation gated by the push-to-talk button (plus a short trailing grace period so the last word isn't clipped). Browsers without Web Speech fall back to recording the push and posting it to ElevenLabs Scribe on release: correct, but roughly a second slower.
- **`lib/textToSpeech.ts`** — streamed PCM playback scheduled through the Web Audio API, with an ordered queue so multi-segment turns play back in the order they were spoken. Falls back to MP3, then to the browser's own `speechSynthesis`, so a call never goes silent.
- **`lib/webrtc.ts`** — data-channel transport with a language handshake. The signaling socket doubles as a fallback transport, so a call still works when P2P can't be established.
- **`lib/translate.ts`** — proxy-backed translation with a local cache and in-flight deduplication.
- **`lib/audio.ts`** — one microphone stream and one AudioContext per call, plus the user-gesture unlock mobile browsers require before they'll play audio.

### Backend (Node + Express + ws)

- **Signaling server** routing SDP offers, answers, and ICE candidates between two peers.
- **`POST /api/tts`** streams from ElevenLabs (`eleven_flash_v2_5` by default) and pipes the bytes through without buffering the clip.
- **`POST /api/translate`** uses the fastest configured provider and falls back to MyMemory, which needs no key.
- **`POST /api/stt`** proxies ElevenLabs Scribe for the compatibility path.
- **`GET /api/capabilities`** tells the client which providers are live, so it only enables live translated captions when the translator is cheap enough to run on interim text.

All API keys stay on the server; the browser never sees one.

## Transport and reachability

Text goes peer to peer over a WebRTC data channel when ICE succeeds. Behind symmetric NAT — common on mobile carriers and corporate wifi — STUN alone isn't enough, so set `VITE_TURN_URL` if you need P2P there. Without TURN those calls fall back to relaying text through the signaling server, which is unnoticeable in practice since only small text messages cross the wire. The call header shows which transport is live.

## Getting Started

### Prerequisites

- Node.js 20+ (verified on Node 22.23.5 / npm 10.9.9)
- Optional: an ElevenLabs API key (natural voices) and a Gemini or DeepL key (fast, high-quality translation)

The app runs with no keys at all — it falls back to the browser's built-in voice and the keyless MyMemory translator. Without an ElevenLabs key, browsers that lack the Web Speech API (e.g. Firefox) cannot transmit speech; the call screen says so up front.

### Backend

```bash
cd signaling-server
npm ci
cp ../.env.example .env   # then fill in the keys you have
npm start
```

Runs on `http://localhost:8080`. On boot it logs which providers it found and warns about unset hardening options.

### Frontend

```bash
npm ci
echo 'VITE_SIGNALING_URL=ws://localhost:8080' > .env.local
npm run dev
```

Speech recognition requires a secure context: `localhost` is fine, but any other host needs HTTPS.

## Communication Engine speech recognition (optional)

Talktual can recognize speech with the Communication Engine (the Rust engine
in `communication-engine/`) on your own computer instead of the browser's
cloud recognizer. It uses the sherpa-onnx streaming Zipformer English model;
your audio goes to a local bridge, not to a cloud speech service.

```bash
communication-engine/adapters/ce-asr-sherpa/scripts/fetch-model.sh ~/ce-models   # once
export CE_SHERPA_MODEL_DIR=~/ce-models/sherpa-onnx-streaming-zipformer-en-2023-06-26
communication-engine/adapters/talktual-bridge/scripts/run-talktual-ce.sh          # bridge + server + app
```

Then open http://localhost:5173 in two windows and talk in English, or open
**http://localhost:5173/#/engine** (in engine builds also Settings › Engine Lab) to test the engine
live, one panel per phase: runtime health and events (1), audio capture (2),
voice activity and quality (3), transcript and language (4), semantic
interpretation — numbers, times, dates, amounts, references and utterance
types with their certainty and revision (5), translation with the engine's
phrasebook or scripted test output (6), the realtime pipeline (7), voice (8:
not connected, it waits for owner decisions), speech output with test tones
(9), conversation — speakers, turns, overlaps and corrections (10), memory,
REWIND and sync (11), routing decisions and fallback (12), modalities —
devices, permissions, captions (13) — and the versioned public API with its
TypeScript SDK (14). Which parts are real and which are scripted is listed in
[`connection-1-10-report.md`](communication-engine/docs/phases/connection-1-10-report.md)
and in the Phase 15 evidence package,
[`communication-engine/docs/release/`](communication-engine/docs/release/README.md). Details,
a step-by-step human test and scoring are in
[`communication-engine/adapters/talktual-bridge/README.md`](communication-engine/adapters/talktual-bridge/README.md).
Without `VITE_ASR_ENGINE=ce`, Talktual behaves exactly as before.

## Testing

| Command | What it runs |
| --- | --- |
| `npm run lint` | TypeScript type-check (`tsc --noEmit`) |
| `npm test` | Client unit/component tests (Vitest + jsdom) |
| `npm run test:server` | Server API + signaling tests (`node:test`, providers stubbed) |
| `npm run build` | Production build |
| `npm run test:all` | All four of the above — the CI gate (`.github/workflows/web.yml`) |
| `npm run test:e2e` | Browser suites against the production build and a real server: smoke, the app through the Communication Engine, relay-only recovery, emulated compatibility and more (needs Playwright + Chromium, and the scripted bridge: `cargo build --example scripted_bridge` in `communication-engine/adapters/talktual-bridge`) |
| `node e2e/privacy-probe.mjs` | Checks that nothing listens in an idle call |
| `node e2e/ce-lab.mjs` / `node e2e/ce-api.mjs` / `node e2e/ce-bridge.mjs` | Engine Lab and API through the scripted bridge; the call and Lab with the real recognizer (needs `CE_SHERPA_MODEL_DIR`). See [the testing guide](communication-engine/docs/release/testing-guide.md) |
| `node e2e/latency.mjs . 30` / `node e2e/perf.mjs` | Emulated turn latency / server benchmark |
| `cd signaling-server && npm run check-config -- --production` | Validates server settings for production (never prints secrets) |

No test makes a live call to a translation, speech or TTS provider: providers are stubbed at the server's `fetch`, and the E2E test scripts the browser's speech recognizer and records speech synthesis. See [docs/phase1/TEST_REPORT.md](docs/phase1/TEST_REPORT.md).

## Configuration

See [.env.example](.env.example) for the full list. The ones that matter most:

| Variable | Where | Effect |
| --- | --- | --- |
| `VITE_SIGNALING_URL` | frontend | Signaling server; its http(s) form is also the API proxy |
| `ELEVENLABS_API_KEY` | backend | Natural TTS voices and STT for browsers without Web Speech |
| `GEMINI_API_KEY` / `DEEPL_API_KEY` | backend | Fast, good translation, and enables live translated captions |
| `ELEVENLABS_TTS_MODEL` | backend | Defaults to `eleven_flash_v2_5`; `eleven_multilingual_v2` sounds better but costs about a second |
| `ALLOWED_ORIGINS` | backend | **Set in production.** Browser origins allowed to use the API and signaling |
| `RATE_LIMIT_PER_MINUTE` / `TRUST_PROXY` | backend | **Set in production.** Per-IP limit on paid endpoints; trust the platform proxy for client IPs |
| `RESUME_GRACE_MS` | backend | How long a dropped participant's seat is held for reconnect (default 20000) |
| `VITE_TURN_URL` | frontend | TURN server for P2P behind symmetric NAT (note: `VITE_*` values are public) |

## Deployment

- **Frontend:** static site (Vercel, Render). Vite inlines `VITE_*` variables at build time, so rebuild after changing them. Never put a secret in a `VITE_*` variable.
- **Backend:** Node web service. Serves the WebSocket signaling endpoint and the HTTP API proxy on one port. Set `ALLOWED_ORIGINS`, `RATE_LIMIT_PER_MINUTE` and (behind a proxy) `TRUST_PROXY=1`.
- **Backend with the Communication Engine (recommended):** one Docker web service from `deploy/engine/Dockerfile` (build context: repository root). It runs the server and the engine bridge together; browsers reach the engine at `/engine` on the same host, and calls and AIR then translate and speak through the engine (Talktual's own providers, keys stay on the server). Set the same variables as above; `ALLOWED_ORIGINS` must list the frontend, or the engine refuses the browser and Talktual uses the server directly. See [docs/engine_connection/PLAN.md](docs/engine_connection/PLAN.md).

## Limitations and troubleshooting

- **"Speech recognition isn't available…"** — the browser has no Web Speech API and the server has no `ELEVENLABS_API_KEY`. Use Chrome/Edge/Safari or configure the key.
- **"Translation unavailable — …"** — every configured translator failed or timed out (8 s). The original words are sent and clearly marked; nothing is passed off as a translation. Check the server log.
- **"No one is waiting on that channel"** — the joiner waited 12 s without the host. Check the code; codes expire after 10 minutes unpaired.
- **Call shows "Disconnected"** — both the signaling socket and the P2P channel dropped. There is no automatic reconnect yet: leave and start a new channel.
- **Privacy:** nothing is captured before you accept the disclosure. Push-to-talk (default) sends audio to the speech service only while the button is held (+0.45 s). Hands-free mode is opt-in, shown by a banner, and paused while the other person's translation plays. See [docs/phase2/PHASE2_PRIVACY_REPORT.md](docs/phase2/PHASE2_PRIVACY_REPORT.md).
- **Network blips:** the call reconnects automatically (the seat is held for 20 s); the other person sees "lost connection — waiting…".
- **Microphone blocked or unplugged:** a notice explains it; fix the cause, then tap the mic button to retry.
- Verified browsers: headless Chromium only. See [docs/phase1/COMPATIBILITY_REPORT.md](docs/phase1/COMPATIBILITY_REPORT.md).

## Architecture (Phase 2)

Realtime behaviour lives in a React-free engine, `src/engine/CommunicationSession.ts`, with explicit state machines, versioned events, privacy gates and bounded buffers. Components read it through `useCommunicationSession()`. Provider/device adapters are in `src/lib/`. See [docs/phase2/PHASE2_ARCHITECTURE.md](docs/phase2/PHASE2_ARCHITECTURE.md).

## VoiceMirror (Phase 3, experimental, off by default)

Builds with `VITE_VOICEMIRROR=1` show a **Voice match** toggle. With the speaker's explicit, per-call consent, the device measures their pitch level while they talk (on device, nothing recorded or stored). It shares one coarse setting so the other person's translated voice follows that pitch level. It **does not clone or reproduce anyone's voice**; see [the evaluation](docs/phase3/PHASE3_EVALUATION_REPORT.md) for what it does and doesn't preserve. Server side: `VOICEMIRROR_ENABLED=1` and an optional `VOICEMIRROR_VOICE_CATALOG` (validated by `check-config`). Evaluation harness: `eval/voicemirror/`.

## Communication Engine (Rust, Phases 1–15)

`communication-engine/` is a separate, product-agnostic Rust workspace for a
reusable communication engine, built in fifteen phases: runtime foundation
(1), native audio (2), audio intelligence (3), speech recognition and
language (4), semantics (5), translation (6), realtime pipeline (7), voice
(8), speech output (9), conversation (10), memory and REWIND (11), routing
(12), modalities (13), versioned API, gateway and SDK (14), and the release
evidence package (15, a candidate, not certified). It does not run in the
browser and does not replace `src/engine/`. Talktual is its first consumer:
with `VITE_ASR_ENGINE=ce`, calls use the engine's recognizer through the
local bridge (`communication-engine/adapters/talktual-bridge/`), and the
Engine Lab drives every phase. Real translation and voice models are not
included: each waits for the owner's approval. See
[communication-engine/README.md](communication-engine/README.md), the
[phase reports](communication-engine/docs/phases/) and the
[release evidence](communication-engine/docs/release/README.md).

## Audit and engineering reports

- Phase 1 (stabilization): [docs/phase1/](docs/phase1/STABILIZATION_REPORT.md)
- Phase 2 (communication engine): [docs/phase2/](docs/phase2/PHASE2_HANDOFF.md)
- Phase 3 (VoiceMirror research & prototype): [docs/phase3/](docs/phase3/PHASE3_HANDOFF.md)
