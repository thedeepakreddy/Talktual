# 14 · R0 model audit (lean launch, step L0)

Result of step **L0** in [13 §6](13-lean-launch.md): for every candidate in
[13 §4](13-lean-launch.md), this page records:
- what exists for each of the app's 31 languages;
- the licence as published;
- where it can be downloaded;
- what stays uncovered.

**How it was checked (2027-01-02):**
- Sources: the projects' own licence files, model cards and model lists (GitHub and huggingface.co).
- **Nothing was downloaded.** No model was run.
- Scores below are the model authors' published numbers, not our measurements. Quality, speed and memory are measured in L2.
- This is an engineering reading of published licences, not legal advice. Anything marked "not read" is excluded until someone reads it.

Languages (from `src/types.ts`): en es fr de it pt nl pl ru uk tr ar fa he hi
te ta ja ko zh id vi th sv da no fi cs el ro hu.

## 1. Summary

| Layer | Own, commercially usable option | Gaps |
|---|---|---|
| Text language ID | **31 / 31**: lingua-rs (Apache-2.0) | none |
| Translation (English ↔ each language, pivot for other pairs) | **30 / 30 languages, both directions**: OPUS-MT / Tatoeba models (Apache-2.0 **or** CC-BY-4.0, our choice) | published scores are weak or unclear from English into fa, te, ta, ja, ko, zh, ar (§3) |
| Speech recognition | **31 / 31 have a candidate**: English live (integrated today), the others per phrase (§4) | quality and CPU cost not measured; te, ta, he, no rely on one broad model |
| Voice | **25 / 31** have at least one usable voice (§5) | **da, he, id, ko, th, tr**: no voice we may use commercially |
| Runtimes | sherpa-onnx (Apache-2.0), CTranslate2 (MIT) + ctranslate2-rs (MIT), candle (MIT/Apache-2.0) | sherpa-onnx ≥ 2.0 no longer turns text into phonemes for most languages (§5.3) |

## 2. Per language

**Key:**
- **Translation** gives the published chrF on the Tatoeba test, for the newest release of each direction: en→x / x→en, where 0.60+ is good.
  - Tatoeba sentences are short, and scores are not comparable across languages. For ja, zh and th the scores are distorted by how words are split.
- **Recognition:** "live" = words appear while speaking; "phrase" = text arrives after each pause (device VAD already finds the pauses).
- **Voices** = usable Piper voices (K = Kokoro-82M also covers the language).

| Lang | Translation en→x / x→en | Recognition | Voices | Verdict |
|---|---|---|---|---|
| en | pivot | live: streaming Zipformer (integrated) · phrase: Parakeet v3 | 20 + K | ready to test |
| es | 0.74 / 0.74 | phrase: Parakeet v3 | 5 + K | ready to test |
| fr | 0.70 / 0.74 | phrase: Parakeet v3 | 4 + K | ready to test |
| de | 0.64 / 0.69 | phrase: Parakeet v3 | 4 | ready to test |
| it | 0.73 / 0.82 | phrase: Parakeet v3 | 3 + K | ready to test |
| pt | 0.69 / 0.76 | phrase: Parakeet v3 | 5 (4 BR, 1 PT) + K (BR) | ready to test |
| nl | 0.73 / 0.76 | phrase: Parakeet v3 | 9 | ready to test |
| pl | 0.67 / 0.71 | phrase: Parakeet v3 | 3 | ready to test |
| ru | 0.65 / 0.72 | phrase: Parakeet v3 · live option: Vosk small, T-one (Apache-2.0) | 3 | ready to test |
| uk | 0.59 / 0.68 | phrase: Parakeet v3 | 6 | ready to test |
| tr | 0.69 / 0.72 | phrase: Qwen3-ASR | **none** | voice gap |
| ar | **0.22** / 0.39 | phrase: Qwen3-ASR | 1 | translation weak |
| fa | **0.36** / 0.57 | phrase: Qwen3-ASR | 4 | translation into fa weak |
| he | 0.60 / 0.69 | phrase: Omnilingual | **none** | voice gap |
| hi | 0.49 / 0.61 | phrase: Qwen3-ASR | 2 + K | fair |
| te | **0.29 / 0.32** | phrase: Omnilingual | 3 | translation weak |
| ta | **0.41 / 0.44** | phrase: Omnilingual | 1 | translation weak |
| ja | 0.26* / 0.50 | phrase: SenseVoice | 1 + K | measure (score distorted) |
| ko | **0.33** / 0.59 | phrase: SenseVoice · live option: Zipformer ko | **none** | voice gap, translation into ko weak |
| zh | 0.14* / 0.52 | phrase: SenseVoice | 1 + K | measure (score distorted) |
| id | 0.64 / 0.65 | phrase: Qwen3-ASR | **none** | voice gap |
| vi | 0.54 / 0.61 | phrase: Qwen3-ASR | 1 | fair |
| th | 0.56* / 0.66 | phrase: Qwen3-ASR | **none** | voice gap |
| sv | 0.75 / 0.77 | phrase: Parakeet v3 | 1 | ready to test |
| da | 0.75 / 0.78 | phrase: Parakeet v3 | **none** | voice gap |
| no | 0.62 / 0.63 | phrase: Omnilingual | 2 | ready to test |
| fi | 0.65 / 0.72 | phrase: Parakeet v3 | 1 | ready to test |
| cs | 0.66 / 0.72 | phrase: Parakeet v3 | 2 | ready to test |
| el | 0.74 / 0.80 | phrase: Parakeet v3 | 1 | ready to test |
| ro | 0.69 / 0.74 | phrase: Parakeet v3 | 1 | ready to test |
| hu | 0.62 / 0.67 | phrase: Parakeet v3 | 3 | ready to test |

\* score distorted by word splitting; only L2 can tell.

Rule from [13 §8](13-lean-launch.md), unchanged: a language keeps today's path for a layer until its own model passes the L2 check for that layer.

## 3. Translation

**Models.** Helsinki-NLP OPUS-MT and Tatoeba-Challenge (Marian transformers).
- **Licence:** every model card and both project READMEs say "Apache-2.0 OR CC-BY-4.0". Either may be chosen; Apache-2.0 avoids CC attribution wording but still needs the NOTICE and credits.
- **Coverage:** English → x and x → English exist for all 30 languages. Other pairs (e.g. hu → de) go through English, which means two passes.
- Sizes on huggingface.co (fp32): base ≈ 300 MB, big ≈ 470 MB per direction; int8 is about a quarter of that.

**Where to download:**
- Most directions have a copy on huggingface.co, as a single-pair model or a tc-big model.
- The directions below are on huggingface.co only as **group models**. Their single-pair models are only on the Tatoeba file server, object.pouta.csc.fi, which this environment does not allow today:

  | Direction(s) | Group model on huggingface.co |
  |---|---|
  | en ↔ fa | en-iir / iir-en |
  | en ↔ te, en ↔ ta | en-dra / dra-en |
  | en ↔ no | en-gmq / gmq-en |
  | en → pl | en-zlw |
  | en → th | en-mul |
  | pt → en, ro → en | ROMANCE-en |

- Choosing which source to use is part of L2.

**Runtimes** (both run these models on CPU; L1 picks one by benchmark):
- **candle:** pure Rust, MIT / Apache-2.0, has a Marian implementation.
- **CTranslate2:** MIT, runs on x86-64 and ARM64 with int8, lists OPUS-MT support. Its Rust bindings `ctranslate2-rs` are MIT; their ARM features are openblas and ruy.

**Weak directions** (en→ar, fa, te, ta, ko; ja and zh unclear). Candidates to test in L2 (licences read):

| Model | Licence | Size (fp32) | Note |
|---|---|---|---|
| M2M-100 418M | MIT | 1.9 GB | one model, all pairs direct |
| M2M-100 1.2B | MIT | larger | better, slower |
| MADLAD-400 3B MT | Apache-2.0 | 11.8 GB | 400+ languages; probably too slow for the lean server; test on free GPU |

**Excluded** (licence): NLLB-200 (CC-BY-NC-4.0), CometKiwi (CC-BY-NC-SA-4.0).
- COMET-22 (Apache-2.0) is usable as a quality metric in L2.

## 4. Speech recognition

All of these run in sherpa-onnx, which the engine already uses. sherpa-onnx's model list and example scripts include them.

| Model | Languages (ours) | Licence (model card) | Mode | Size (fp32 on HF) |
|---|---|---|---|---|
| Streaming Zipformer en 2023-06-26 | en | Apache-2.0 | live | small (integrated today) |
| NVIDIA Parakeet-TDT 0.6B v3 | 25 European: en es fr de it pt nl pl ru uk sv da fi cs el ro hu (+8 not in our list) | CC-BY-4.0 | phrase | 2.5 GB (int8 ≈ ¼) |
| SenseVoice Small | zh en ja ko (+yue) | FunASR Model Licence v1.1: commercial use permitted; credit the authors and keep the name | phrase | 0.9 GB |
| Qwen3-ASR 0.6B | zh en ar de fr es pt id it ko ru th vi ja tr hi nl sv da fi pl cs fa el hu ro (30 languages + 22 dialects) | Apache-2.0 | phrase (model also streams) | 1.9 GB; heaviest on CPU, must be measured |
| Meta Omnilingual ASR CTC 300M | 1,600+ languages, including te ta he no | Apache-2.0 | phrase | 1.3 GB |
| Vosk small ru, T-one (ru) | ru | Apache-2.0 | live | small |
| Streaming Zipformer ko 2024-06-16 | ko | Apache-2.0 (model card); training data licence not read | live | small |

**Not chosen:**
- Kroko community models (es/fr/de): CC-BY-SA; usable, but share-alike, and Parakeet covers these languages.
- Moonshine models for languages other than English: licence "other" with an empty card, so excluded.
- NVIDIA Nemotron streaming (en): NVIDIA's own licence, not read.
- Whisper (MIT/Apache-2.0): covers everything but is slow on CPU; kept as an L2 comparison only.

**User-visible effect:**
- Outside English, own recognition gives the text **after each pause**, not word by word.
- Translation already waits for the end of a phrase, so the translated voice is not delayed by this. Only the live captions of the speaker's own words change.
- Browser recognition stays available per language until the own model passes.

## 5. Voices

### 5.1 Piper voices (rhasspy/piper-voices)
The collection's current list (`voices.json`) has 148 voices in our 31 languages. Each voice's model card was read for two things:
- **Dataset licence:** drop NC, "unknown", "not stated", "all rights reserved" and AGPL.
- **The base model it was fine-tuned from:** drop voices fine-tuned from the *Ryan* voice (its dataset is CC BY-NC-SA) or from *lessac* (Blizzard 2013 licence; the page is not reachable from here, so the voice is treated as not usable).

Usable after both checks (dataset CC0, public domain, CC-BY, CC-BY-SA, Apache-2.0 or MIT; base rdh = CC0, hifi_tts_92 = CC-BY-4.0, or trained from scratch):

| Lang | Usable voices (medium quality unless noted) |
|---|---|
| en | 20 (e.g. en_US-hifi_tts_92, en_GB-cori, en_GB-alba, en_US-ljspeech, en_US-joe, en_GB-northern_english_male) |
| es | es_ES-davefx, es_ES-carlfm, es_ES-sharvard, es_MX-ald, es_MX-claude (high) |
| fr | fr_FR-gilles, fr_FR-siwis, fr_FR-mls, fr_FR-upmc (CC-BY-SA) |
| de | de_DE-thorsten, de_DE-thorsten_emotional, de_DE-mls (de_DE-kerstin dropped in L2, see below) |
| it | it_IT-paola, it_IT-serena (medium, high) |
| pt | pt_BR-edresson, pt_BR-cadu, pt_BR-faber, pt_BR-jeff, pt_PT-tugão |
| nl | 9 (nl_NL-alex, nl_NL-pim, nl_NL-ronnie, nl_BE-rdh, nl_BE-nathalie, …) |
| pl | pl_PL-darkman, pl_PL-gosia, pl_PL-mc_speech |
| ru | ru_RU-denis, ru_RU-dmitri, ru_RU-natasha |
| uk | uk_UA-lada, uk_UA-ukrainian_tts, uk_UA-mykyta/oleksa/tetiana (high) |
| ar | ar_JO-clartts |
| fa | fa_IR-amir, fa_IR-ganji, fa_IR-ganji_adabi, fa_IR-reza_ibrahim |
| hi | hi_IN-rasa_female, hi_IN-rasa_male |
| te | te_IN-padmavathi, te_IN-venkatesh, te_IN-google (CC-BY-SA) |
| ta | ta_IN-google (CC-BY-SA) |
| ja | ja_JP-kokoro |
| zh | zh_CN-chaowen |
| vi | vi_VN-vais1000 |
| sv | sv_SE-nst |
| no | no_NO-nvcc, no_NO-talesyntese |
| fi | fi_FI-harri |
| cs | cs_CZ-jirka, cs_CZ-kasandra |
| el | el_GR-rapunzelina |
| ro | ro_RO-mihai |
| hu | hu_HU-anna, hu_HU-berta, hu_HU-imre |

**Dropped, with the reason:**

| Language | Voice(s) | Reason |
|---|---|---|
| da | talesyntese | lessac base |
| de | kerstin (low) | Ryan base: its model card at revision `8d2c956` says "Finetuned from U.S. English Ryan voice" (found in L2) |
| he | saspeech | "see dataset URL", not readable here |
| id | news_tts | NC |
| ko | kss | NC |
| th | tsync2 | NC |
| tr | dfki | NC |
| zh | xiao_ya | NC |
| zh | huayan | unknown |
| sv | alma, lisa | not stated |
| ru | ruslan | NC |
| ru | irina | unknown |
| hi | pratham, priyamvada | NC |
| ja | hi_fi_captain | NC |
| fr | tom | AGPL |
| en | ryan, l2arctic, hfc_*, semaine | NC |
| en | lessac, amy and similar | unread or lessac licences |

Piper medium voices are 63–79 MB each.

**Model cards re-read in L2 (revision `8d2c956`).** Besides kerstin above:
the cards of te_IN-padmavathi and te_IN-venkatesh ("Trained by: PravalX")
and cs_CZ-kasandra ("my own original recordings") do not say which base
model they were fine-tuned from, if any. Their datasets are CC BY 4.0. The
owner decides whether that is enough before they ship (asked in the L2
report). uk_UA-lada, sv_SE-nst and no_NO-nvcc say "Trained from scratch".

**Which files (found in L1, 2027-01-02).** The table above is for the voices as `rhasspy/piper-voices` publishes them now (revision `8d2c956`, 2026-12-31). Upstream has been retraining voices on clean bases (rdh, hifi_tts_92) with Piper 1.5.
- The sherpa-onnx repacks (`vits-piper-*`) are **older builds** of some of the same voices. Their model cards for hu_HU-anna, de_DE-thorsten and en_US-joe still say "Finetuned from U.S. English lessac voice", so they fail the rule above. Use only the upstream files, pinned by revision and checksum (`ce-own-models/scripts/fetch-own-models.sh`).
- Piper 1.5 voices merge English diphthongs into single symbols (`vowel_clusters`) and were trained on NFD-decomposed phonemes. The engine does both; without the clusters, a speech-recognition check of en_US-joe misheard "down", "go", "brown cow" and "say".
- Licences of the four voices fetched for L1: anna CC0 (dataset) with the hifi_tts_92 base (CC BY 4.0, NVIDIA Hi-Fi TTS); thorsten and joe CC0 with the rdh base (CC0); en_GB-cori CC BY 4.0.

### 5.2 Kokoro-82M
Apache-2.0 weights. Languages: American and British English, Spanish, French, Hindi, Italian, Japanese, Brazilian Portuguese and Mandarin.
- In sherpa-onnx as `kokoro-multi-lang-v1_0` / `v1_1` (int8 available).
- Some voices list a CC BY training source; the credits page must name them.

### 5.3 Phonemes: a blocker for L1 to solve
sherpa-onnx removed espeak-ng and piper-phonemize in version 2.0 (its changelog: "Remove espeak-ng and piper-phonemize", #4055). Since then:
- Piper and Kokoro voices need their phonemes from a **lexicon** or from an **external phonemizer**.
- sherpa-onnx ships lexicons only for a few languages: English, Vietnamese, Persian, Chinese (jieba) and a Hindi example.
- The engine's current sherpa-onnx archive (v2.0.3) contains no espeak-ng, so nothing GPL is linked today.

Options (owner decision D-27):
1. **espeak-ng as a separate process on the server** (GPL-3.0).
   - Running it on our own server distributes nothing. Our code does not link it; the engine passes text in and gets phonemes back.
   - Fastest to ship.
   - Not allowed inside a mobile app we distribute (on-device mode later).
2. **Own pronunciation in Rust:** per-language rules (most of our languages are spelled regularly) plus generated lexicons for irregular languages (en, fr, da).
   - Needed anyway before on-device voices (S4); slower to ship.

**Recommendation:** option 1 for L1–L3, option 2 as its own task before S4.

**Decided (D-27, 2027-01-02): option 1.** The engine starts `espeak-ng -q --ipa` per clause (about 8 ms each) and feeds the phonemes to sherpa-onnx as codepoints (`ce-own-models`, `phonemize.rs` and `piper.rs`).

### 5.4 The six languages without a voice (da, he, id, ko, th, tr)
- **Meanwhile:** the phone's or browser's own voice for these languages. It is on-device, free and needs no licence from us. The app already has this fallback.
- **Candidates found, not chosen yet:**
  - Coqui VITS Danish (BSD-3-Clause, Common Voice CC0 data; in sherpa-onnx as `vits-coqui-da-cv`). Quality unknown.
  - Coqui Glow-TTS Turkish (MIT). Needs conversion to ONNX.
  - Supertonic 2 (Korean, OpenRAIL). Its use restrictions must be read first.
- **Lasting fix:** record about 1–2 hours of one consenting native speaker per language (CC0, our own rights) and train a Piper voice. This is free on a free GPU apart from the speaker's time. It is also the way to get better voices in every language later.

## 6. Shortlist for the owner to approve (decision D-26)

**These downloads are for L1 and L2 testing only.** Nothing goes to production before L3 and the owner's test.

| # | What | Licence | From |
|---|---|---|---|
| 1 | 60 translation directions (English ↔ 30 languages), single-pair or group models as in §3 | Apache-2.0 or CC-BY-4.0 | huggingface.co (single-pair copies of ~10 directions: object.pouta.csc.fi, to be allowed only if L2 needs them) |
| 2 | M2M-100 418M, M2M-100 1.2B; MADLAD-400 3B on a free GPU only | MIT / Apache-2.0 | huggingface.co |
| 3 | Parakeet-TDT 0.6B v3, SenseVoice Small, Qwen3-ASR 0.6B, Omnilingual ASR CTC 300M: sherpa-onnx int8 builds | CC-BY-4.0 / FunASR v1.1 / Apache-2.0 / Apache-2.0 | sherpa-onnx GitHub releases |
| 4 | 1–3 usable Piper voices per language from §5.1 (about 50 voices, ≈ 3.5 GB) | per voice, as listed | huggingface.co |
| 5 | Kokoro-82M multi-language (sherpa-onnx int8 build) | Apache-2.0 | sherpa-onnx GitHub releases |
| 6 | Libraries: lingua-rs; candle **or** CTranslate2 + ctranslate2-rs (after benchmark); aarch64 sherpa-onnx libraries (checksums recorded, as for x86-64 today) | Apache-2.0 / MIT | crates.io, GitHub |
| 7 | espeak-ng (Debian package) as a separate process, only if D-27 option 1 is chosen | GPL-3.0 | Debian packages |

**Memory estimate** for the lean server (int8, to be confirmed in L2):

| Part | Estimate |
|---|---|
| Translation | ≈ 5–7 GB |
| Recognition | ≈ 2.5 GB |
| Voices | ≈ 3.5 GB |
| **Total** | **≈ 11–13 GB** |

That fits the 24 GB Oracle server. An 8 GB server needs the bounded load-on-first-use cache from [13 §4](13-lean-launch.md).

**Obligations that come with it:**
- A credits page in the app and repository listing each model, author, licence and source. CC-BY and CC-BY-SA voices and SenseVoice require attribution, and SenseVoice must keep its name. *In the app since L2:* Settings → Credits and licences, from the catalogue of the models the server runs (`/api/credits`); in the repository: the credits table in `communication-engine/adapters/ce-own-models/README.md`.
- The licence text and checksum of every model are stored with it in the model registry.

## 7. What this changes in the lean plan
- Recognition: own candidates exist for all 31 languages instead of "English + a few". The browser stays as the per-language fallback until each passes L2.
- Voice: 25 languages get own voices; six use the device voice meanwhile (§5.4).
- L1 gains one task: phonemes for the voices (§5.3, D-27).
- Translation: seven languages are expected to need a larger model or to keep today's path longer (§3).
