# 02 · System architecture

## 1. Shape of the system

```
                           ┌──────────────────────────── REGION (e.g. eu-central) ───────────────────────────────┐
 Devices                   │                                                                                      │
 ┌───────────────┐  WebRTC │  ┌────────────┐   gRPC    ┌──────────────────────┐   gRPC (streaming)               │
 │ App (web/iOS/ │◀──audio─┼─▶│ Media edge │◀────────▶│ Conversation service │◀──────────┐                      │
 │ Android)      │         │  │ (Rust, SFU)│  frames   │ (Rust, CE engine;    │           │                      │
 │ Rust core:    │  WS/WT  │  └────────────┘           │  one actor per       │   ┌───────┴──────────────────┐   │
 │ VAD, DSP      │◀─control┼─▶┌────────────┐           │  conversation)       │   │ Inference pools           │   │
 │ voice shaping,│         │  │ Edge       │──────────▶│  layers L1–L10       │   │  ASR  (GPU + CPU)         │   │
 │ OCR, offline  │  HTTPS  │  │ gateway    │           └──────────┬───────────┘   │  LID  (CPU)               │   │
 │ models        │◀───────▶│  │ (Rust)     │                      │ events         │  MT   (CPU NMT + GPU LLM) │   │
 └───────────────┘         │  └─────┬──────┘                      ▼                │  TTS  (CPU/GPU)           │   │
                           │        │               ┌────────────────────────┐     │  OCR  (CPU/GPU)           │   │
                           │        ▼               │ NATS JetStream (events)│     └───────────────────────────┘   │
                           │  ┌───────────────┐     └───────┬────────────────┘                                     │
                           │  │ Account, voice│             ▼                                                      │
                           │  │ profile, org, │     ┌────────────────┐   ┌──────────────┐   ┌───────────────────┐  │
                           │  │ billing, API  │────▶│ PostgreSQL     │   │ Valkey       │   │ Object storage     │  │
                           │  │ key services  │     │ (accounts etc.)│   │ (hot state)  │   │ (models, packs)    │  │
                           │  └───────────────┘     └────────────────┘   └──────────────┘   └───────────────────┘  │
                           └──────────────────────────────────────────────────────────────────────────────────────┘
                                          ▲ global: DNS latency routing · account directory · model registry · usage warehouse
```

Three planes:

| Plane | Purpose | Latency class |
|---|---|---|
| **Realtime plane** | Media edge, conversation service, inference pools | milliseconds; per-sentence budget in [05](05-latency.md) |
| **Control plane** | Edge gateway, accounts, voice profiles, organisations, API keys, billing, configuration | tens of milliseconds; not on the per-sentence path |
| **Data and learning plane** | Usage metering, quality evaluation, model registry, language-pack builds, analytics | seconds to days; never on the live path |

## 2. Services

All services are Rust (tokio) unless stated. Each is a separate deployable
with its own health checks, metrics and limits; all are stateless except
the conversation service (in-memory actors with checkpoints) and the data
stores.

| Service | Responsibility | Built from (existing code) | Scaling unit |
|---|---|---|---|
| **Edge gateway** | TLS termination (rustls), WebSocket and WebTransport for control, REST, auth (session tokens, API keys), origin checks, per-user/per-key rate limits, routing to the right conversation node, instant-join links | `signaling-server/server.js` (Node) is **rewritten in Rust**; `ce-api` gateway (Phase 14) | stateless pods behind a regional L4 load balancer |
| **Media edge** | WebRTC termination (str0m, sans-IO), Opus decode/encode, jitter buffer, packet-loss concealment, server-side VAD check, forwarding frames to the conversation service; SFU fan-out for conferences | new; `ce-audio` conversion and real-time handoff | pods pinned to nodes with high network throughput; ~5–10k concurrent streams per node (benchmark) |
| **Conversation service** | One actor per conversation running the engine layers L1–L10: language detection, recognition orchestration, meaning, translation, voice, delivery, multi-speaker assembly, captions, fallbacks | `communication-engine` runtime, `ce-orchestrate`, `ce-conversation`, `ce-delivery`, `ce-route`, `ce-semantic`, `ce-translate`, `ce-speech`, `ce-voice`, `ce-memory`, `ce-modality` | actors spread across nodes by consistent hashing on conversation id; state checkpointed to Valkey every sentence for failover |
| **ASR pool** | Streaming and chunked speech recognition, batched on GPUs; CPU streaming models for high-volume languages | `ce-asr-sherpa` adapter (sherpa-onnx), `ce-speech` contracts | GPU nodes (batch size per model), CPU nodes |
| **LID pool** | Spoken language identification (small audio model) | `ce-speech::language` (text LID exists) | CPU |
| **MT pool** | Fast neural translation (CPU) and context-aware language-model translation (GPU) with glossary, formality and locale packs | `ce-translate` contracts, engine's `talktual.services` adapter pattern | CPU nodes (NMT), GPU nodes (LLM) with continuous batching |
| **TTS pool** | Base voices per language (small models), streaming synthesis | `ce-delivery` synthesizer contracts (Phase 9) | CPU first, GPU for high-volume languages |
| **OCR pool** | Server-side text reading for scripts the device cannot read | new; `ce-modality` frame contracts (Phase 13) | CPU/GPU |
| **Identity service** | Accounts, sign-in (Apple, Google, passkeys, email link), sessions, devices, guests, organisation SSO (OIDC, SAML) | new | stateless + PostgreSQL |
| **Voice profile service** | Voice-type numbers, consent ledger, erase, audit; the Phase 8 lifecycle, persisted and encrypted | `ce-voice` lifecycle (Phase 8: grants, consent, erasure, audit) | stateless + PostgreSQL + KMS |
| **Organisation and admin service** | Teams, roles, glossaries, data-residency settings, audit log for business customers | new | stateless + PostgreSQL |
| **Billing and metering** | Usage events (seconds of speech, characters, frames), plans, quotas, invoices; Stripe and app-store receipts | `ce-api` metering (Phase 14) | event consumers + ClickHouse + PostgreSQL |
| **Public API service** | Versioned REST and streaming API for developers, API keys, webhooks | `ce-api` (Phase 14 gateway, streams, credentials) | stateless |
| **Telephony gateway** | SIP trunks and RTP to the media edge (contact centres) | new (D-21) | stateless media pods |
| **Meeting connectors** | Bots or apps for Zoom, Teams, Meet | new (D-22) | per meeting |
| **Pack builder** | Builds offline language packs (small models, phrasebook, voices) and locale style packs | `src/local` phrasebook | batch jobs |
| **Quality service** | Evaluation runs per language, regression gates, human review queue | Phase 15 evidence tooling | batch jobs (spot GPUs) |
| **Model registry** | Versioned model artifacts, checksums, licences, rollout state | ADR-0023 checksum discipline | object storage + PostgreSQL |

## 3. The engine inside the conversation service

The conversation service hosts the Communication Engine as a library (no
extra hop). Each conversation is an actor with bounded queues; each layer is
a module behind the existing engine contracts (adapters, events, revisions,
capabilities, locality and consent checks). Layers call inference pools
through one client interface with deadlines, hedging and fallbacks
(`ce-route`). Layer detail: [03](03-engine-layers.md).

```
audio frames ─▶ L1 capture & activity ─▶ L2 language detection ─▶ L3 recognition ─▶ L4 segmentation & endpointing
                                                                                          │
           L8 delivery ◀─ L7 voice shaping ◀─ L6 translation ◀─ L5 meaning & protection ◀─┘
               │
               └─▶ audio to listener(s) + captions      L9 multi-speaker (AIR) · L10 vision (Lens) run alongside
```

## 4. Data flows

### 4.1 Talk: device to device (the core path)

1. Both devices join a conversation through the edge gateway (control over
   WebSocket/WebTransport) and open a WebRTC audio connection to the
   **media edge in their nearest region**. The conversation is anchored in
   one region (D-05 rule: the region with the lowest combined round trip to
   both participants; usually the same region).
2. Speaker's device runs **L1 on the device**: capture at 16 kHz, noise
   suppression, voice-activity detection and preliminary endpointing. Only
   speech is sent (silence is not transmitted: saves roughly half the
   uplink and half the recognition compute).
3. Media edge decodes Opus and streams 20 ms frames to the conversation
   actor.
4. Actor: L2 confirms the language (priors from the account plus audio),
   L3 streams recognition (partials every ~150 ms), L4 decides sentence
   boundaries, L5 protects numbers/names and adds context, L6 translates
   (draft immediately, final when the sentence ends), L7 synthesises the
   base voice and applies the speaker's voice-type shaping, L8 sequences
   delivery.
5. Listener receives: translated audio over WebRTC and captions (source
   partials, translated drafts, finals with revisions) over the control
   channel.
6. If the listener's device can synthesise well enough, the actor sends
   **text plus voice-type numbers** instead of audio and the device
   synthesises locally (cost lever; [06 §4](06-scale-and-cost.md)).

### 4.2 Face to face (one device)

Same engine, one audio source. L2 language detection decides direction per
sentence (the two languages are known after the first sentence each). The
split screen shows each side its own language. Voice output through the
speaker is optional. Offline: if language packs are installed, the whole
path runs on the device (small models).

### 4.3 Nearby (two devices, same room)

Same as Talk. Extra: echo and cross-talk handling, because both phones hear
both people. The engine uses the device that hears each speaker loudest and
suppresses the other (L1 cross-device arbitration by signal level and
timing).

### 4.4 AIR

One device, many speakers, many languages. L9 segments by speaker within the
session (D-09), L2 detects language per segment, each speaker gets a
distinct base voice and shaping from their (ephemeral) voice type. Captions
grouped by speaker.

### 4.5 Lens

On-device OCR first (Apple Vision or Android ML Kit, free and offline);
frames the device cannot read (unsupported script, too small, handwriting)
go to the OCR pool. Text blocks with layout go through L5 (menu and sign
context) and L6; the device draws the overlay. Camera frames are never
stored.

### 4.6 Conference (one to many)

Speaker audio → recognition once → translation **once per target language**
→ synthesis once per language → fan-out through SFU cascades (WebRTC) to
thousands of listeners, or low-latency HLS for very large audiences. Cost
grows with the number of languages, not the number of listeners.

### 4.7 Developer API

Same conversation service behind the public API: a streaming session (audio
in, translated audio and text out), text translation, captions, Lens. API
keys, quotas and metering through the control plane.

## 5. Protocols

| Link | Protocol | Notes |
|---|---|---|
| Device ↔ edge (control) | WebSocket now, WebTransport (HTTP/3) when available; messages in Protocol Buffers, versioned (`talktual.v2`) | one connection per device; multiplexes captions, events, control |
| Device ↔ media edge (audio) | WebRTC (ICE, DTLS-SRTP, Opus 16–24 kHz, 20 ms frames, in-band FEC, DTX) | TURN over TCP/443 for restrictive networks |
| Edge ↔ services | gRPC (tonic) with deadlines and cancellation; mTLS | streaming RPCs for audio and tokens |
| Services ↔ events | NATS JetStream subjects per domain (`usage.*`, `audit.*`, `quality.*`) | at-least-once, idempotent consumers |
| Public API | REST (JSON) + WebSocket streaming; OpenAPI and protobuf schemas published | versioned URLs (`/v1`), deprecation policy in [09](09-business-platform.md) |
| Telephony | SIP over TLS, SRTP | via trunk provider |

**Protocol v2 message families** (control channel): `session.*` (join,
leave, resume with token), `lang.*` (detected, corrected), `caption.*`
(partial, draft, final, revised, with stable ids and revision numbers, as in
the engine today), `voice.*` (voice-type numbers for device synthesis),
`delivery.*` (playback started/ended, cancelled), `quality.*` (confidence,
"check this"), `fix.*` (user correction), `error.*` (typed, with
retryability, following the engine's `ErrorCategory`).

Resume: a dropped connection resumes within 30 s with a resume token; the
actor keeps the conversation and replays missed captions (extends today's
`RESUME_GRACE_MS` seat holding).

## 6. Data

### 6.1 Stores

| Store | Holds | Why this one | Licence |
|---|---|---|---|
| PostgreSQL (managed or Patroni cluster), one primary per region for regional data + a global directory | accounts, organisations, voice-type profiles (encrypted), consents, API keys (hashed), glossaries, subscriptions | proven, relational, strong consistency | PostgreSQL |
| Valkey (cluster) | conversation checkpoints, resume tokens, rate-limit counters, presence | fast ephemeral state; Redis-compatible, open licence | BSD-3 |
| NATS JetStream | events: usage, audit, quality signals | light, Rust client, at-least-once | Apache-2.0 |
| ClickHouse | usage analytics and metering aggregates, latency and quality metrics (no content) | cheap columnar analytics | Apache-2.0 |
| Object storage (S3-compatible) | model artifacts, language packs, evaluation sets; **no user audio by default** | cheap, durable | — |

### 6.2 Core entities (simplified)

```
users(id, created_at, primary_lang, langs[], country, age_band, prefs jsonb, status)
devices(id, user_id, platform, push_token, last_seen)
voice_profiles(id, user_id, version, params_ciphertext, key_id, consent_id, created_at, erased_at)
consents(id, user_id, purpose, text_version, granted_at, withdrawn_at, evidence)
orgs(id, name, region, plan, residency, sso_config)
memberships(user_id, org_id, role)
glossaries(id, org_id|null, source_lang, target_lang, entries jsonb, version)
locale_packs(id, locale, version, content_ref, reviewed_by, published_at)
api_keys(id, org_id, prefix, hash, scopes[], created_at, revoked_at)
usage_events(ts, org_id|user_id, product, unit, quantity, region)   -- ClickHouse
subscriptions(id, owner, plan, source{stripe|apple|google}, status, period_end)
```

No table holds transcripts or audio. History, if enabled, lives on the
user's device (encrypted with a device key), optionally synced end-to-end
encrypted (D-15).

### 6.3 Data residency

Regional data (accounts, profiles, org data) lives in the user's or
organisation's home region. EU users are stored in the EU. Conversations are
processed in the anchoring region; for an EU organisation with residency
enforced, anchoring is restricted to EU regions.

## 7. Regions and edge

- **Start:** one region in the EU (Frankfurt or Amsterdam; Budapest round
  trip about 15–25 ms), two availability zones.
- **Then:** US East, India, Southeast Asia (Singapore), Middle East, Latin
  America (São Paulo), Japan/Korea, as demand appears (D-06).
- Clients pick the region by DNS latency routing plus a client-side
  measurement (ping three candidates at app start, cache the result).
- TURN servers in every region (coturn, BSD) until the Rust media edge
  offers TURN itself.
- Global services (account directory, model registry, billing warehouse)
  run active-passive across two regions.

## 8. Technology stack (Rust first)

| Concern | Choice | Licence | Notes |
|---|---|---|---|
| Async runtime | tokio | MIT | already used by the engine |
| HTTP, WebSocket | axum, hyper, tokio-tungstenite | MIT | tungstenite already used by the bridge |
| WebTransport / QUIC | quinn, wtransport | MIT/Apache-2.0 | when browser support is broad |
| TLS | rustls with aws-lc-rs | Apache-2.0/ISC | no OpenSSL in Rust services |
| gRPC | tonic, prost | MIT | |
| WebRTC | str0m (sans-IO) | MIT/Apache-2.0 | chosen for control and scale; webrtc-rs as alternative (ADR) |
| Audio codecs | Opus via `opus` bindings (libopus, BSD) | BSD | |
| ONNX inference (VAD, LID, zipformer ASR, TTS, OCR) | ort (ONNX Runtime bindings), sherpa-onnx | MIT/Apache-2.0 | sherpa-onnx already integrated |
| Fast NMT inference | CTranslate2 via Rust bindings | MIT | benchmark bindings vs a small C++ sidecar (ADR) |
| LLM inference | benchmark gate: mistral.rs (Rust) vs vLLM (Python) vs TensorRT-LLM; Rust gateway in front in every case | MIT / Apache-2.0 | "Rust first", decided by throughput per GPU dollar at our latency target (ADR-0046) |
| Database access | sqlx | MIT/Apache-2.0 | compile-time checked queries |
| Valkey client | fred or redis-rs | MIT | |
| Events | async-nats | Apache-2.0 | |
| Auth | webauthn-rs (passkeys), openidconnect, samael (SAML) | MPL-2.0 / MIT | |
| Crypto | aws-lc-rs / RustCrypto (argon2 only if passwords are ever allowed) | Apache-2.0/ISC | the engine's gate A-5 (crypto library) is resolved by this choice (D-12) |
| Observability | tracing, opentelemetry, Vector (Rust) for logs | MIT / MPL-2.0 | |
| Client core | one Rust crate compiled to iOS/Android (UniFFI) and web (wasm-bindgen) | MPL-2.0 / MIT | see [08](08-clients.md) |
| Load testing | goose (Rust) | Apache-2.0 | |
| Orchestration | Kubernetes with KEDA autoscaling, NVIDIA GPU operator | Apache-2.0 | |
| Secrets | cloud KMS, or OpenBao | MPL-2.0 | not HashiCorp Vault (BSL) |

Rejected for licence reasons (business use or redistribution risk): Redis
8 (AGPL/SSPL choice), Redpanda (BSL), HashiCorp Vault and Nomad (BSL).
Grafana/Loki/Tempo are AGPL: acceptable only run unmodified and internal,
or replaced by a managed service (D-24).

## 9. Failure behaviour (degradation ladder)

Each layer has an explicit next step down. The user always sees what level
they are on; nothing is silently swapped for something worse.

| Layer | Normal | Step down | Last resort |
|---|---|---|---|
| Recognition | GPU model for the language | CPU streaming model or smaller GPU model | device recognizer; "audio unclear" |
| Translation | context LLM | fast NMT | cached phrase, or "translation unavailable" with the original shown, marked |
| Voice | base voice + shaping | base voice without shaping | captions only, with a notice |
| Region | anchor region | failover region (resume token) | on-device offline mode |
| Media | WebRTC UDP | TURN TCP/443 | control-channel audio (WebSocket), higher latency |

Load shedding: when a pool is saturated, new sentences get the step-down
path immediately with a "busy" signal (the engine already reports
`QueueSaturated` instead of queuing without bound).

## 10. What happens to today's code

| Today | Future |
|---|---|
| `communication-engine/` (15 crates, ~160k lines) | **Kept and extended**: becomes the conversation service core. New adapters for own models replace the `talktual.services` provider adapters. |
| `adapters/talktual-bridge` | Superseded by the edge gateway + conversation service; its protocol becomes protocol v2; its tests move with the logic. |
| `adapters/ce-asr-sherpa` | Kept: the first own recognizer; extended to more models. |
| `signaling-server/` (Node) | Rewritten in Rust as the edge gateway; Node version runs until parity and is then retired. |
| `src/` React app (~32k lines) | Kept as the web client (UI unchanged in spirit); its audio, VAD, DSP and protocol code move into the shared Rust core (WASM). |
| `src/intelligence/protect.ts` (placeholder protection) | Moves into Rust (L5) and is extended to numbers, money, dates, addresses. |
| `src/local` (phrasebook, on-device registry) | Becomes the offline pack format. |
| `src/voicemirror` (pitch level matching) | Generalised into L7 voice shaping. |
| `ce-voice` (Phase 8: DSP analysis, lifecycle) | Kept: analysis and lifecycle for voice-type profiles; persisted by the voice profile service. |
| Provider adapters (Gemini, DeepL, MyMemory, ElevenLabs) | Kept as fallback only during migration; removed when each own layer passes its gate (O-01). |
