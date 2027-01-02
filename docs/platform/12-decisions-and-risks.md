# 12 · Decisions and risks

## 1. Decisions already made by the owner

| # | Decision | Date |
|---|---|---|
| M-01 | Engine runs on the server; every browser goes through it | 2026-12-31 |
| M-02 | Build our own instead of third-party providers | 2027-01-02 |
| M-03 | Voice: **no cloning model**; small voice model + DSP shaping to each user's voice type | 2027-01-02 |
| M-04 | Accounts hold language and voice sample so nothing needs selecting later | 2027-01-02 |
| M-05 | Include everything from the "what else did I miss" list | 2027-01-02 |
| M-06 | Cost efficient, Rust first, industry grade, 100,000+ concurrent | 2027-01-02 |
| M-07 | Start with Option B: own small models on one CPU server (~$0–20/month); GPUs later with credits or revenue ([13](13-lean-launch.md)) | 2027-01-02 |

## 2. Decisions the owner must make

| # | Decision | Recommendation | Needed by |
|---|---|---|---|
| D-01 | Approve this plan's direction | approve | S0 |
| D-02 | Budget | **Decided (M-07):** lean launch ≈ $0–20/month; tests on free GPUs and startup credits; GPU spend only when credits or revenue cover it | decided |
| D-03 | Use an **open AI language model, self-hosted**, for the translation tier (needed for natural, local, context-aware translation, O-16). Not a provider; runs on our servers | approve | S0 |
| D-04 | Approve the model shortlist after the R0 licence audit and R1 benchmarks | decide on evidence | S0 exit |
| D-05 | Conversation anchoring: process each conversation in the region nearest both people; EU-only processing for EU business customers who require it | approve | S1 |
| D-06 | Regions and order after the EU launch region | EU first, then by user demand | S7 |
| D-07 | Where to buy compute: bare-metal CPU + specialised GPU cloud (cheapest) vs one hyperscaler (simpler) | bare-metal CPU + GPU cloud, on Kubernetes | S1 |
| D-08 | Sign-in methods; guests may join without an account | Apple, Google, passkeys, email link; guests yes | S1 |
| D-09 | AIR within-session speaker grouping (biometric processing; engine gate A-1): approve with consent, notice, memory-only, DPIA — or turn-based only with one voice | approve with the safeguards; disable where local law forbids | S5 |
| D-10 | Store accounts and voice-type profiles in PostgreSQL, encrypted (engine gate A-2) | approve | S1 |
| D-11 | Voices: train our own small voices where licensed ones are missing; hire voice actors under written commercial licences; use CC0 data | approve | S2 |
| D-12 | Cryptography library (engine gate A-5): aws-lc-rs / RustCrypto for hashing API keys, signatures, encryption | approve | S1 |
| D-13 | Audio retention (engine gate A-3): none by default; only business events with organiser opt-in and attendee notice | approve | S6 |
| D-14 | Lens method (engine gate A-4): device OCR (Apple Vision, ML Kit) + PaddleOCR on server | approve | S5 |
| D-15 | History: on device only, or also end-to-end encrypted sync across devices | on device first; sync later | S4 |
| D-16 | On-device mode for remote calls carries end-to-end encrypted text (MLS) | approve, later stage | S4+ |
| D-17 | Children: minimum age per country; under it guest-only, no voice profile | approve | S1 |
| D-18 | Legal entity, data protection officer, terms, privacy policy (a lawyer drafts) | owner action | before public launch |
| D-19 | Business model: free tier size, subscription price, business and API pricing, quota values (engine gate A-6) | decide with cost data from S2 | S4 |
| D-20 | Team: hire, contract, or grow gradually; which roles first | start ≈ 10–12 engineers + design + native reviewers | S0 |
| D-21 | Telephony provider for contact centres | choose at S6 by price and coverage | S6 |
| D-22 | Meeting platforms order (Zoom, Teams, Meet) | by pilot customer demand | S6 |
| D-23 | Mobile apps: native UI + shared Rust core (recommended) vs Tauri shell | native UI + Rust core | S4 |
| D-24 | Observability: self-hosted (Grafana stack is AGPL; fine unmodified and internal) vs managed service | self-hosted at first, managed if ops load grows | S1 |
| D-25 | Each deployment to production and each public launch (engine gate A-7) | owner approves per stage exit | every stage |
| D-26 | Approve the L0 shortlist and its downloads for L1/L2 testing ([14 §6](14-model-audit.md)) | **Decided 2027-01-02:** approved | decided |
| D-27 | Phonemes for own voices: espeak-ng as a separate server process (GPL-3.0, not linked, not distributed) vs own Rust pronunciation first ([14 §5.3](14-model-audit.md)) | **Decided 2027-01-02:** espeak-ng as a separate server process for L1–L3; own Rust pronunciation before on-device voices (S4) | decided |
| D-28 | Voice for da, he, id, ko, th, tr (no usable open voice) ([14 §5.4](14-model-audit.md)) | **Decided 2027-01-02:** device voice meanwhile; record consenting native speakers (CC0) and train own voices later | decided |

Engine approval gates from Phases 10–15 map as: A-1 → D-09, A-2 → D-10,
A-3 → D-13, A-4 → D-14, A-5 → D-12, A-6 → D-19, A-7 → D-25.

## 3. ADRs to write (continuing the engine's numbering)

| ADR | Subject |
|---|---|
| 0042 | Platform architecture and principles (this plan) |
| 0043 | Cells, regions and conversation anchoring |
| 0044 | Protocol v2 (client ↔ edge) and resume |
| 0045 | Conversation actor, checkpointing and failover |
| 0046 | LLM serving: benchmark gate between Rust and non-Rust engines |
| 0047 | Translation cascade and router; protected-item verifier — **written** for the L1 subset ([ADR-0047](../../communication-engine/docs/architecture/adr/0047-translation-cascade-and-verifier.md)) |
| 0048 | Voice bank and DSP voice shaping (no cloning) — **written** for the L1 subset ([ADR-0048](../../communication-engine/docs/architecture/adr/0048-voice-bank-and-dsp-shaping.md)) |
| 0049 | Threat model (STRIDE) for the platform |
| 0050 | Client architecture: shared Rust core, native UIs, web |
| 0051 | Identity, accounts and guests |
| 0052 | Voice profile persistence and encryption |
| 0053 | Data stores (PostgreSQL, Valkey, NATS, ClickHouse) |
| 0054 | Model registry and licence policy |
| 0055 | Observability stack and content-free logging |
| 0056 | Media edge (str0m) and audio path |
| 0057 | Locale style packs: content, review and retrieval |
| 0058 | AIR speaker grouping (only if D-09 is approved) |

## 4. Risk register

| # | Risk | Impact | Likelihood | Mitigation |
|---|---|---|---|---|
| P-01 | Own translation is worse than Gemini/DeepL for some pairs | high | medium | evaluation gates; providers removed per pair only after a win; fine-tuning and locale packs; larger model for hard pairs |
| P-02 | LLM translation too slow for the latency target | high | medium | NMT drafts, prefix caching, speculative decoding, clause streaming, smaller distilled models; deadline fallback |
| P-03 | No good licensed voice for some Tier 1 languages | medium | high | train our own voices (CC0 data, hired voice actors); mark voice unavailable until ready |
| P-04 | DSP shaping sounds artificial at large pitch/size differences | medium | medium | pick the closest base voice first; limit shaping ranges; listener MOS gate |
| P-05 | GPU prices or availability change | medium | medium | multiple GPU providers, reservations for baseline, CPU/NMT fallback, device offload |
| P-06 | A model's licence changes or is found incompatible | high | low | licence audit on record; registry allows swapping; avoid models with custom or restrictive terms |
| P-07 | Regulation (biometric laws, EU AI Act, data transfers) | high | medium | DPIA, consent, memory-only AIR grouping, per-jurisdiction feature switches, legal review |
| P-08 | Scope is very large for the team | high | high | strict stage order, exit criteria, core path first; defer Tier 2/3 and integrations until the core is excellent |
| P-09 | App store rules (subscriptions, background audio, App Clip limits) | medium | medium | follow store guidelines early; web join as a fallback for instant join |
| P-10 | Meeting platforms deny or restrict bots | medium | medium | desktop app fallback capturing system audio; pursue partner programmes |
| P-11 | Low-end phones cannot run device components | medium | high | capability tiers; server fallback; measure on real low-end devices |
| P-12 | Too little data for Tier 2/3 languages | medium | high | partnerships, paid native speakers, CC0 community data; text-first launch |
| P-13 | Migration breaks today's users | high | low | fallbacks kept, parity tests, canary per cell, instant rollback |
| P-14 | Semantic endpointing cuts people off | medium | medium | conservative thresholds per language, premature-cut metric with alerting, user-adjustable patience |
| P-15 | Security breach or data leak | high | low | content never stored, encryption, least privilege, pen tests, bug bounty, incident plan |
| P-16 | Abuse of translation for harassment or fraud | medium | medium | reporting, blocking, rate limits, guest link expiry, abuse signals without reading content |
| P-17 | Cost per minute higher than estimated | medium | medium | R1 benchmarks before commitment; levers in [06 §4](06-scale-and-cost.md); cost per minute on every dashboard |
| P-18 | Protected item (number, price, dose) mistranslated | high | low | deterministic protection + verifier + hard SLO; care mode confirmations |
| P-19 | A model's licence is misread, changes, or a voice inherits limits from its base model | high | low | per-model licence text and checksum in the registry; base model checked ([14 §5.1](14-model-audit.md)); anything unread is excluded |
