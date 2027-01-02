# 13 · Lean launch (Option B): own models on one small server

Owner decision M-07 (2027-01-02): start with **our own small models on one
CPU server** costing about $0–20 per month, instead of the $2–5k/month GPU
launch in [06 §6](06-scale-and-cost.md). GPUs and the large translation
model come later, when startup credits or revenue pay for them.

This document is the plan for that first step. It is a subset of the full
platform plan, built so that nothing has to be thrown away when the
platform grows.

## 1. Goal and honest expectations

| Aspect | Lean launch | Full platform (later) |
|---|---|---|
| Cost | $0–20 per month (plus free credits for testing) | scales with users ([06](06-scale-and-cost.md)) |
| People talking at once | measured in L2 on 4 cores: 32 connected per bridge; on one language pair, about 16 speaking at once with translation p95 ≈ 1.1 s (24 at 1.7 s); several pairs share the cores ([evidence](../../communication-engine/docs/phases/evidence/lean-l2/README.md)) | 100,000+ |
| Translation | small open translation models (no GPU) | + context language model on GPU (D-03) |
| Translation quality | below Gemini/DeepL at first; measured per language against MyMemory (today's free default) and must not be worse | must beat the providers (O-16) |
| Voice | own voices per language + DSP shaping toward each speaker's voice type (no cloning, M-03) | same, more voices |
| Recognition | own candidates for all 31 languages ([14 §4](14-model-audit.md)): English live, the others per phrase; the browser's recognition stays per language, clearly labelled, until the own model passes L2 | all own (GPU tiers) |
| Third-party translation and voice services | **none** in the default path | none |
| Accounts | none yet: language and voice numbers kept on the user's device | accounts (S1) |

Because there is no round trip to another company's servers, translation
and voice may be as fast as or faster than today; this is measured in L2,
not assumed.

## 2. The server

| Choice | What it is | Cost | Notes |
|---|---|---|---|
| **Oracle Cloud Always Free** (preferred) | Ampere A1 ARM: 4 cores, 24 GB memory, as offered when this plan was written | $0 | verify the offer when signing up; free capacity is sometimes unavailable in busy regions; needs a card for identity |
| Hetzner ARM (CAX-class) or x86 (CPX-class) | 4 cores, 8–16 GB | about €7–20/month | reliable fallback; 8 GB needs lazy model loading (§4) |
| Render free (today's setup) | 512 MB | $0 | too small for own models; stays as the current app's host until L3 |

**ARM note:** the project's model fetch script downloads x86-64 native
libraries today. An ARM build needs the aarch64 sherpa-onnx libraries with
their own recorded checksums (task in L1).

## 3. Architecture (one server, one container)

```
browser / phone ── wss /engine ──▶ Talktual server ── loopback ──▶ engine bridge (Rust)
                                                                    ├─ L1 activity (device VAD in the browser)
                                                                    ├─ L2 language: account-free priors + lingua-rs text LID
                                                                    ├─ L3 recognition: sherpa-onnx CPU models (en + others with models);
                                                                    │                  browser recognition for the rest (temporary)
                                                                    ├─ L5 protection: numbers, prices, dates, names (Rust)
                                                                    ├─ L6 translation: small translation models on CPU, pivot via English
                                                                    ├─ L7 voice: own voices (sherpa-onnx) + DSP shaping (Rust)
                                                                    └─ L8 delivery (exists, Phase 9)
```

- It is today's deployment (`deploy/engine`) with **new engine adapters**
  in place of the `talktual.services` adapters that call providers. The
  front end does not change: it already sends every phrase and every voice
  request through the engine.
- Provider code paths stay in the code, **off by default**, until each own
  layer has passed its check; then they are removed (O-01).

## 4. Components and candidate models

Audited in [14-model-audit.md](14-model-audit.md) (step L0): coverage per
language, licences, what was excluded and why, and the shortlist awaiting
approval (D-26).

| Layer | Candidate | Licence (as published) | Runtime | Memory (approx.) |
|---|---|---|---|---|
| Translation | OPUS-MT (Marian) models, English ↔ each language; other pairs pivot through English | CC-BY-4.0 (attribution in the app) | Rust: candle (pure Rust, has a Marian implementation) or CTranslate2 via Rust bindings; chosen by benchmark | ~75–300 MB per direction |
| Translation fallback for missing pairs | M2M-100 418M | MIT | same | ~0.5–1.7 GB |
| Voice | Piper voices that pass the audit (25 languages) and Kokoro-82M where it covers the language; device voice for da, he, id, ko, th, tr meanwhile ([14 §5](14-model-audit.md)) | per voice / Apache-2.0 | sherpa-onnx (Apache-2.0), already in the engine; phonemes per D-27 | ~65–80 MB per voice |
| Voice shaping | pitch, formant, tempo, brightness shaping from the speaker's measured voice type | ours | Rust DSP, built on `ce-voice` analysis (Phase 8) | negligible |
| Recognition | English streaming Zipformer (integrated); Parakeet-TDT 0.6B v3, SenseVoice Small, Qwen3-ASR 0.6B, Omnilingual ASR 300M for the rest ([14 §4](14-model-audit.md)) | Apache-2.0 / CC-BY-4.0 / FunASR v1.1 | sherpa-onnx | ~0.2–0.6 GB each (int8) |
| Text language ID | lingua-rs + `ce-speech::language` | Apache-2.0 / ours | Rust | small |
| Speech activity | browser VAD (device) | — | existing front end | — |

**Memory plan:** about 60 translation directions + 31–60 voices fit in 24 GB
when quantised; on an 8 GB server, models load on first use and the least
recently used are unloaded (bounded cache, engine rule).

## 5. What the user experiences

- Same app and screens as today.
- First visit: language taken from the browser or phone; a 20-second voice
  sample is optional. The voice numbers (not audio) are kept **on the
  device** (local storage), so next time nothing needs selecting on that
  device. Accounts arrive in S1 and will import them.
- Translations and the translated voice come from our own models; Settings
  › About says so.
- For languages where recognition is not yet our own, Settings says "speech
  recognition by your browser" for that language.

## 6. Steps

| Step | Work | Exit check |
|---|---|---|
| **L0 · R0 audit** (free) — **done:** [14](14-model-audit.md) | licence audit and coverage table for exactly the §4 candidates, for all 31 languages; shortlist for the owner | owner approves the shortlist and its downloads (D-26) |
| **L1 · Adapters** — **done:** [ADR-0047](../../communication-engine/docs/architecture/adr/0047-translation-cascade-and-verifier.md), [ADR-0048](../../communication-engine/docs/architecture/adr/0048-voice-bank-and-dsp-shaping.md), evidence `communication-engine/docs/phases/evidence/lean-l1/` | engine adapters: own translation (with pivot and protection verifier), own voice + DSP shaping; ARM build of the native libraries; the provider adapters switched off by default | all engine and browser tests pass with the new adapters (models stubbed in CI, real models in a local test) |
| **L2 · Measure** (free GPUs/CPUs for testing: Kaggle, Colab, or the server itself) | quality per language vs MyMemory (today's free default) on evaluation sentences; voice naturalness samples per language; latency; how many people at once on 4 cores | owner listens to voices and reads translation samples; numbers recorded |
| **L3 · Deploy** | one container on the chosen server (Oracle free or Hetzner), HTTPS, the website pointed at it | owner tests real conversations (Budapest situations) |
| **L4 · Own recognition for more languages** | add sherpa CPU models as they pass; each replaces browser recognition for its language | per-language check |
| **L5 · Grow** | when usage or credits allow: GPU translation model (D-03), GPU recognition, accounts (S1) — the full plan from [11](11-roadmap.md) | — |

Meanwhile (free, any time): apply to startup credit programmes (Google for
Startups, AWS Activate, Microsoft for Startups, NVIDIA Inception).

## 7. When to move beyond the lean server

Move to the next stage of the full plan when any of these holds:
- more than ~70 % of the server's capacity is used at peak for a week;
- a language's translation quality cannot reach its check with small models;
- startup credits or revenue cover a GPU server.

## 8. Risks specific to the lean launch

| Risk | Mitigation |
|---|---|
| Oracle free capacity unavailable or account limits | Hetzner fallback at about €7–20/month |
| Small models' quality too low for some languages | measured in L2 against today's free default; a language keeps its current path until its own model passes; published scores already flag ar, fa, te, ta, ko (and maybe ja, zh) ([14 §3](14-model-audit.md)) |
| Voices need phonemes (sherpa-onnx ≥ 2.0 dropped espeak-ng) | D-27: espeak-ng as a separate server process first, own Rust pronunciation before on-device voices ([14 §5.3](14-model-audit.md)) |
| 4 cores overloaded | bounded queues and connection caps (exist); "busy" step-down instead of slow failure; move to L5 |
| Free server reclaimed or rebooted | container restarts automatically; nothing stored on the server that is not rebuilt from the image |
| Attribution duties (CC-BY models) | credits page in the app and repository, generated from the model registry |
