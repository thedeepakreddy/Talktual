# 09 · Business platform

Everything here runs on the same engine and realtime plane as the consumer
app; business products add control-plane features, integrations and
contracts.

## 1. Public API

**Products:**

| API | Input → output | Transport |
|---|---|---|
| Streaming speech translation | audio in → translated audio + captions out | WebSocket (and WebRTC for browsers) |
| Streaming captions | audio in → source and translated captions | WebSocket |
| Text translation | text → text (with context, register, glossary) | REST |
| Speech synthesis | text + language (+ voice type numbers) → audio | REST / WebSocket streaming |
| Lens | image → text blocks + translations + layout | REST |
| Language detection | audio or text → language | REST |

**Design rules:**
- Versioned (`/v1`, `/v2`); a version is supported at least 12 months after
  its successor ships; deprecations announced in headers and changelog.
- Idempotency keys on mutating REST calls; resumable streams with cursors
  (already designed in Phase 14: streams, credit, resume, dedupe).
- Errors are typed (the engine's `ErrorCategory`), with retryability.
- Protobuf and OpenAPI schemas published; SDKs generated, then hand-polished.
- Usage metered per second of audio, per character, per image.

**SDKs:** TypeScript (browser + Node; grows from `src/sdk`), Python, Swift,
Kotlin, Rust, Go. Swift/Kotlin wrap `talktual-core` (UniFFI) so mobile SDKs
get device VAD and shaping for free.

**Developer experience:** dashboard with keys, usage, logs (metadata only),
playground, quick-starts, status page, changelog; free developer tier.

## 2. Talktual Live (conferences and events)

- Organiser creates an event: languages, speakers, schedule, branding.
- Venue audio in via a hardware encoder (SRT or RTMP), a laptop app, or a
  meeting platform connector.
- **Simultaneous mode** (L4 wait-k policy): translation lags the speaker by
  2–3 seconds, like a human interpreter.
- Listeners join by QR code or link; their language is detected from the
  phone; listen on earbuds or read captions; no account.
- Fan-out: SFU cascades for up to tens of thousands over WebRTC; low-latency
  HLS for larger audiences (a few seconds more lag).
- Big-screen captions output (browser source for OBS/vMix/venue screens).
- **Human interpreter channel:** an interpreter can take over a language at
  any time; their audio replaces the machine channel for that language.
- Event glossary (speaker names, product names) loaded before the event;
  recognition biasing from the agenda and slides.
- Post-event (opt-in by organiser, with notice to attendees): transcripts and
  translations as documents.

## 3. Talktual Voice (contact centres and phones)

- **Phone lines:** SIP trunk (provider chosen in D-21) → telephony gateway
  → media edge. Caller and agent each hear their own language; agent sees
  live captions in both languages.
- **Integrations:** common contact-centre platforms via their media
  streaming interfaces (for example Amazon Connect, Genesys, Twilio Media
  Streams, Five9), prioritised by customer demand.
- **Agent desktop widget:** captions, suggested replies in the customer's
  language, glossary.
- **Chat and email translation** for support tools (Zendesk, Intercom,
  Freshdesk) through the text API.
- Narrowband audio (8 kHz) handled by recognition models fine-tuned for
  telephone speech.

## 4. Talktual Meetings

- Zoom: Realtime Media Streams / Meeting SDK app; Microsoft Teams: meeting
  bot (Graph communications) and app; Google Meet: add-on and Meet Media
  API where available. Each needs the platform's review and approval
  (D-22).
- Each participant chooses to hear translated audio, captions, or both, in
  their language; the meeting itself continues normally.
- Fallback for any platform: the Talktual desktop app captures system audio
  and shows captions and translated audio locally.

## 5. Organisation features

| Feature | Detail |
|---|---|
| Admin console | members, roles (owner, admin, member, billing), usage by team, policies |
| Single sign-on | OIDC and SAML 2.0; SCIM provisioning for large customers |
| Glossaries | per organisation and language pair; terms, do-not-translate lists, preferred translations; versioned; enforced in L5 |
| Policies | allowed modes (e.g. disable AIR), voice output, history allowed or not, data residency, retention (default zero) |
| Audit log | admin actions, sign-ins, key use (no content), exportable to the customer's SIEM |
| Data residency | EU-only (or other region) processing and storage |
| White-label | custom domain, logo and colours for Live and the join page |

## 6. Service levels

| Plan | Availability | Support | Latency commitment |
|---|---|---|---|
| Free / Plus | best effort (target 99.9 %) | help centre, email | none |
| Business | 99.9 % | business-hours response, named channel | published p95 targets |
| Enterprise | 99.95 % (multi-region failover) | 24/7 for severity 1, account manager | contractual p95 per region |

Status page with per-region, per-product health; incident post-mortems
published for customer-impacting incidents.

## 7. Billing

- Consumer: subscriptions via Stripe on the web, and Apple/Google in-app
  purchase in the apps (store rules); entitlements unified in the billing
  service.
- Business: per seat + usage overage, invoices, VAT handling, purchase
  orders for enterprise.
- API: per unit (seconds of audio, characters, images), prepaid credits and
  monthly invoicing, spend caps and alerts.
- Metering is event-based (NATS → ClickHouse), idempotent, reconciled daily
  against the conversation service's own counters (Phase 14's "usage
  reconciles" check, made continuous).
