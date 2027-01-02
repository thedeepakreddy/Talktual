# 04 · Models

Rules for every model we run:

1. **Commercial use allowed**, in every country we serve (the EU included),
   with no user-count cap we could hit at 8 billion people. Licences are
   listed **as published when this plan was written** and are re-verified in
   the R0 licence audit before anything is downloaded; the audit result is
   recorded per model in the model registry.
2. **Checksum-pinned** artifacts in our own registry (extends ADR-0023), never
   pulled from the internet at runtime.
3. **Measured before use:** quality per language, latency at our batch size,
   memory, cost per hour of audio or per million tokens, on our hardware.
4. **Replaceable:** every model sits behind an engine adapter contract, so a
   better model is a configuration change plus an evaluation run.

No AI model is used for voice cloning (O-03).

## 1. Recognition (L3)

| Candidate | Languages | Licence (as published) | Use |
|---|---|---|---|
| sherpa-onnx streaming transducer models (Zipformer family) | per-language models: English (already integrated), Chinese, Korean, French, Russian and others | Apache-2.0 | **CPU tier** for high-volume languages; lowest cost and latency |
| NVIDIA Parakeet TDT 0.6B v3 | 25 European languages (including Hungarian) | CC-BY-4.0 (attribution) | **GPU tier** for European languages; very high throughput |
| OpenAI Whisper large-v3-turbo | ~99 languages | MIT | **GPU tier** for all other languages; also language identification |
| Whisper small/base, Moonshine-class small models | multilingual (small) / limited | MIT | **device** offline packs |
| Our own fine-tunes of the above | where a language underperforms | inherits base licence | Tier 1 gaps (accents, city names) |

Serving: sherpa-onnx and ONNX Runtime through Rust (`ort`) on CPU; GPU
models in chunked-streaming mode with dynamic batching (a Rust batcher in
the ASR pool collects chunks from many streams per GPU step). Quantisation:
INT8 on CPU, FP16/INT8 on GPU, verified per language (quantisation can hurt
some languages more than others).

## 2. Language identification (L2)

| Candidate | Licence | Use |
|---|---|---|
| ECAPA-TDNN trained on VoxLingua107 (SpeechBrain) | Apache-2.0 | spoken LID, CPU, ~20 ms per 2 s clip |
| Whisper language head (from the GPU recognizer) | MIT | second opinion at no extra cost |
| lingua-rs | Apache-2.0 | text LID in Rust, no download |
| Engine `ce-speech::language` | ours | text LID with uncertainty (exists) |

## 3. Translation (L6)

### 3.1 Fast NMT tier (CPU)

| Candidate | Coverage | Licence | Notes |
|---|---|---|---|
| OPUS-MT (Marian) models | hundreds of pairs, mostly to/from English | CC-BY-4.0 | small (tens of MB), very fast on CPU with CTranslate2 INT8; pivot through English for missing pairs |
| MADLAD-400 (3B), distilled to small students | 400+ languages | Apache-2.0 | broad coverage; distil into small models per language group |
| M2M-100 (418M / 1.2B) | 100 languages, any direction | MIT | fallback for pairs OPUS-MT lacks |

Plan: **distil our own small NMT students** (per language family) from the
LLM tier's output plus licensed parallel data. This gives the quality of the
big model at the cost of a small one, and we own the result.

### 3.2 Context LLM tier (GPU)

| Candidate family | Licence (as published) | Notes |
|---|---|---|
| Qwen3 (dense, e.g. 8B–14B; or mixture-of-experts variants) | Apache-2.0 | strong multilingual quality; permissive |
| Mistral Small 3.x (24B) | Apache-2.0 | strong European languages |
| Gemma 3 | Gemma Terms of Use (commercial allowed, use policy applies) | good multilingual; custom licence needs legal review |
| Llama 3.x | Llama Community Licence: **700M monthly-user cap**, use policy | cap conflicts with the 8-billion goal: avoid as core |

Plan:
1. Benchmark 3–4 candidates on our evaluation sets (all Tier 1 pairs,
   everyday speech, politeness, idioms, protected items) at INT4/FP8.
2. Pick one base model; **fine-tune translation adapters (LoRA)** on licensed
   conversational parallel data and native-editor corrections.
3. Serve with continuous batching, prefix caching (the per-conversation
   context prefix is reused every sentence), speculative decoding with a
   small draft model, FP8 or INT4-AWQ weights.
4. Re-evaluate the base model every 6 months; swapping is a registry change
   plus evaluation.

### 3.3 Licence traps (examples found while planning; not to be used as core)

| Model | Problem |
|---|---|
| NLLB-200 | CC-BY-NC-4.0: non-commercial |
| Tower (Unbabel) instruct models | CC-BY-NC-4.0: non-commercial |
| Aya / Aya Expanse | CC-BY-NC: non-commercial |
| Hunyuan-MT | community licence excludes the EU, UK and South Korea (as published) |
| Meta MMS (speech and TTS) | CC-BY-NC: non-commercial |
| XTTS, F5-TTS weights, Fish-Speech | non-commercial licences; also cloning models (excluded by O-03) |
| CometKiwi (quality estimation) | CC-BY-NC-SA: not for production QE |

## 4. Meaning layer models (L5)

Mostly deterministic Rust. Small models only where rules are not enough:

| Task | Method | Licence |
|---|---|---|
| Entity protection | rules + patterns per locale (numbers, money, dates, addresses) in Rust; the engine's `ce-semantic` entity passes | ours |
| Semantic completeness (endpointing) | tiny classifier per language family (distilled from the LLM), ONNX, CPU | ours |
| Locale pack retrieval | small multilingual embedding model (e.g. multilingual-e5-small, MIT) + in-memory index per locale | MIT |
| Formality, intent | rules + the LLM's own judgement inside the translation prompt | ours |

## 5. Voice (L7)

| Candidate | Languages | Licence (as published) | Notes |
|---|---|---|---|
| Kokoro-82M | ~8 (en, es, fr, hi, it, ja, pt, zh) | Apache-2.0 | very natural for its size; runs on CPU and phones |
| Piper voices (VITS) | many languages, including Hungarian | engine code: MIT (original repo, archived); newer fork is GPL-3.0; **each voice has its own licence** | use the MIT-era runtime path via sherpa-onnx; audit each voice |
| MeloTTS | en, es, fr, zh, ja, ko | MIT | |
| Matcha-TTS / VITS architectures | any, if we train | MIT | **our own voices** for gaps |

Plan:
1. Coverage matrix: for each Tier 1 language, list licensed voices, their
   quality (native MOS) and voice types. Gaps are filled by **training our
   own small voices** (VITS/Matcha class, ~20–60 MB) from CC0 recordings
   (Mozilla Common Voice) or from hired voice actors under a written
   commercial licence. A small voice trains in days on one GPU.
2. All voices run through sherpa-onnx (Apache-2.0) on server and devices.
3. Voice shaping is DSP in Rust (no model), see [03 L7](03-engine-layers.md).

## 6. Vision (L10)

| Candidate | Licence | Use |
|---|---|---|
| Apple Vision text recognition | platform API (free, on device) | iOS device tier |
| Google ML Kit text recognition v2 | free SDK, on device | Android device tier (Latin, Chinese, Devanagari, Japanese, Korean) |
| PaddleOCR (PP-OCR family) | Apache-2.0 | server tier and Android scripts ML Kit lacks |

## 7. Serving and hardware

| Pool | Hardware class | Runtime | Notes |
|---|---|---|---|
| CPU ASR, LID, NMT, TTS, OCR | modern x86 (AMD EPYC class) or ARM (Graviton/Ampere) | ONNX Runtime, CTranslate2, sherpa-onnx via Rust | cheapest per stream; scale horizontally |
| GPU ASR | inference GPUs (L4 / L40S class) | ONNX Runtime CUDA/TensorRT, or Triton if benchmarks favour it | batch chunks across streams |
| GPU LLM | L40S for mid models; H100/H200 class at large scale | ADR-0046 benchmark gate: mistral.rs vs vLLM vs TensorRT-LLM | continuous batching, prefix caching, speculative decoding |
| GPU TTS (high-volume languages) | L4 class | ONNX Runtime | only if CPU cost per audio-minute is higher |

Model registry entry (per artifact): name, version, source URL, licence text
and audit date, checksum, languages, quantisation, evaluation results,
hardware profile, rollout stage (shadow → canary → live → retired).

## 8. Language coverage plan (toward 8 billion people)

1. **R0:** coverage matrix for Tier 1 × every layer (recognition, LID, NMT,
   LLM translation, voice, OCR, offline). Each cell: model, measured
   quality, gap.
2. **Tier 1 launch:** every cell passes its gate or is marked unavailable in
   the app.
3. **Tier 2:** add languages where recognition (Whisper) and translation
   (LLM + MADLAD students) pass; voices follow via training.
4. **Tier 3:** text and captions first; a data programme (partnerships,
   paid native speakers, CC0 community recordings) builds recognition and
   voices over time.

## 9. Updating models safely

- **Shadow:** the new model runs on a copy of traffic (no content stored;
  metrics only) or on evaluation sets.
- **Canary:** 1 % → 10 % → 50 % → 100 % per language, with automatic
  rollback on latency or quality regression.
- **Locale packs** update independently (content, not models), reviewed by
  two native editors, with the same canary rule.
