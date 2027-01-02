# 11 · Roadmap

Stages are ordered by dependency and by value: the core path (Talk, device
to device) becomes fully our own first, because it is the core feature and
where provider costs are highest. Every stage keeps the app working: old
paths stay as fallbacks until the new one passes its gate. Sizes are
relative (S < M < L < XL); calendar time depends on team size (D-20).

> **Start:** the lean launch in [13](13-lean-launch.md) (owner decision
> M-07) comes first: own small models on one $0–20/month server. The stages
> below follow when usage, credits or revenue allow; S0's benchmarks run on
> free GPUs (Kaggle, Colab) and startup credits.

## S0 · Decisions and research (S)

- Owner decisions in [12](12-decisions-and-risks.md) (budget, regions,
  models shortlist, AIR grouping, accounts, pricing direction).
- **R0 licence audit** of every candidate model (written result per model).
- **R0 coverage matrix:** Tier 1 languages × layers, with gaps.
- **R1 benchmarks** on rented hardware (no production): recognition WER and
  streams per GPU/CPU; LLM candidates' quality and tokens/s at our latency;
  NMT quality and speed; voices' MOS; DSP shaping quality; OCR per script.
- Evaluation sets v1 for Tier 1 (commissioned dialogues and recordings).
- DPIA draft; threat model ADR.
- Updated cost model from R1 numbers.

**Exit:** owner approves model choices, budget and the S1–S3 scope.
**Owner tests:** listens to voice samples (base voices, with and without
shaping) and reads translation samples per language; picks.

## S1 · Foundation (L)

- Rust **edge gateway** (replaces the Node signaling server; parity tests
  run against both).
- **Protocol v2** (protobuf over WebSocket), resume tokens.
- **Conversation service** hosting the engine as a library, one actor per
  conversation, checkpoints to Valkey; today's provider adapters plugged in
  as fallback adapters.
- **Identity service:** accounts (Apple, Google, passkeys, email link),
  guests, languages in the account.
- **Voice profile service:** Phase 8 lifecycle persisted, encrypted; the
  20-second enrollment on device.
- Infrastructure: Kubernetes, one region, two zones, CI/CD to staging and
  production, observability and SLO dashboards, cost-per-minute metric.
- Web app switched to protocol v2; languages come from the account.

**Exit:** the current app works on the new foundation with no regression
(all existing e2e suites green plus new ones), accounts live, 1,000
concurrent simulated users per cell pass load tests.
**Owner tests:** signs up, records voice, starts a conversation; settings
remembered on a second device.

## S2 · Own translation and own voice (XL)

- **L5 meaning and protection** in Rust (numbers, money, dates, names,
  addresses; context; register; glossary; locale packs v1 for Tier 1,
  written by native editors).
- **L6 cascade:** phrase cache, CPU NMT drafts, GPU LLM finals with
  streaming, router, verifier.
- **L7 voice:** voice bank per Tier 1 language (licensed + own-trained to
  fill gaps), DSP voice shaping (Rust, server and device via the core).
- Providers for translation and voice move to fallback-only, then are
  removed per language as each passes its gate.

**Exit:** every Tier 1 pair meets or beats the provider baseline on the
evaluation sets; protected items 100 %; voice MOS within the agreed margin;
first-audio p95 ≤ 1.6 s with the new path; cost per minute measured.
**Owner tests:** real conversations in Budapest situations (shop, taxi,
pharmacy) in several pairs; judges naturalness and slang.

## S3 · Own listening and the realtime media path (XL)

- **Media edge** (WebRTC, Rust, str0m), device VAD/endpointing in the core.
- **L2 language detection** with priors; **L3 recognition** tiers (CPU
  streaming, GPU Europe model, GPU multilingual); **L4 semantic
  endpointing**; contextual biasing.
- Browser speech recognition retired; ElevenLabs speech-to-text removed.
- Device synthesis path (text + voice numbers to capable listeners).

**Exit:** no third-party speech, translation or voice provider in the core
path (O-01 met for Talk); latency targets in [05](05-latency.md) met at p50
and p95 in the launch region; WER per language at or below gate.
**Owner tests:** the full core experience with strangers, no language
selection at any point.

## S4 · Product experience (L)

- Instant join (QR, NFC, link) with web join, App Clip, Instant App.
- **Face to face** split-screen mode with automatic direction.
- Nearby mode with cross-device arbitration.
- Fix-in-one-tap corrections, confidence marks, care mode.
- Native iOS and Android apps on the Rust core; offline language packs;
  phrasebook; history on device (opt-in).
- Accessibility (captions-only, screen readers, simple mode), app UI
  localised into Tier 1 languages.

**Exit:** time from app open to first translated words ≤ 10 s for a new
guest; accessibility audits pass; store releases approved.
**Owner tests:** gives the phone to people who have never seen the app.

## S5 · AIR and Lens (L)

- AIR: per-segment language detection, multiple languages at once, speaker
  grouping (only if D-09 approved), voice per speaker.
- Lens: device OCR, server OCR for other scripts, layout-preserving overlay,
  live mode, menu understanding.

**Exit:** AIR handles a three-speaker, two-language café recording within
the grouping and accuracy gates; Lens passes per-script gates on Tier 1
menus and signs.
**Owner tests:** AIR in a busy Budapest café; Lens on real menus and signs.

## S6 · Business platform (L)

- Public API v1 and SDKs (TypeScript, Python, Swift, Kotlin first).
- Organisations, admin console, SSO, glossaries, policies, audit log,
  billing (Stripe, invoices), usage dashboards.
- **Talktual Live** (conferences) with simultaneous mode and fan-out.
- First telephony integration (D-21) and one meeting platform (D-22).
- SOC 2 Type I.

**Exit:** a pilot customer in each of: events, customer service, meetings.
**Owner tests:** runs a mock conference with listeners in three languages.

## S7 · Scale and resilience (L)

- Cells in production, second and third regions (D-06), cross-region
  failover, predictive autoscaling.
- Load test at 100,000 simulated concurrent users (and 2× headroom) with
  recorded speech, latency SLOs held.
- Chaos drills, disaster-recovery drill, SOC 2 Type II started, ISO 27001
  planned.

**Exit:** 100k concurrent load test passes at target latency and cost per
minute; failover drill passes.

## S8 · Reach: Tier 2 languages and beyond (continuous)

- Add languages in batches as each passes its gates; train voices; build
  locale packs; data partnerships for the long tail.

## Parallel tracks (all stages)

- Quality programme (evaluation sets, native reviewers) from S0 onward.
- Security and privacy work (DPIA, pen tests) before each public release.
- Cost tracking: cost per minute reviewed at every stage exit.

## Immediate next steps after approval

1. Record the owner decisions (D-01…D-24) as ADRs 0042+.
2. Start R0: licence audit and coverage matrix (paperwork and public
   documentation only; no downloads until each model is approved).
3. Rent benchmark hardware for R1 once the shortlist is approved (spend
   within the approved budget).
4. Commission Tier 1 evaluation dialogues and hire native reviewers for the
   first languages (Hungarian, English, German, Spanish first, given the
   Budapest reference case).
5. Begin S1 foundation work in parallel (it does not depend on model
   choices).
