# 03 · Engine layers

Each layer is a module of the Communication Engine with a contract (input,
output, events, revisions), a latency budget ([05](05-latency.md)), a
fallback and a quality gate. Layers communicate through the engine's
existing event and revision model: a later, better result **revises** an
earlier one by id; nothing is duplicated or lost.

Legend: **Where** = device (D), server (S), or both (D/S).

---

## L1 · Capture and activity (D/S)

- **Input:** microphone audio (device), or RTP audio (telephony), or a
  media file (API).
- **Work:** resample to 16 kHz mono; noise suppression (RNNoise-class DSP,
  BSD, or the engine's own spectral methods); automatic gain; echo
  cancellation (platform AEC on phones, WebRTC AEC in browsers);
  **voice-activity detection** (Silero VAD, MIT, ONNX; with the engine's
  `ce-audio-intel` spectral VAD as fallback); noise level and clipping
  measurement (`ce-audio-intel` quality and conditions).
- **Output:** speech frames with timestamps, activity scores, condition
  flags (noisy, clipped, far-field).
- **Why on the device:** silence is not sent (cost), endpointing starts
  immediately (latency), the room loudness decides hands-free vs
  press-to-talk (UX).
- **Nearby mode:** cross-device arbitration picks the device closest to the
  speaker by level and arrival time; the other device's copy is suppressed.
- **Budget:** ≤ 30 ms added (one 20 ms frame plus processing).
- **Fallback:** server-side VAD if the device cannot run it.
- **Gate:** VAD miss rate and false trigger rate measured on noisy street,
  café, taxi and hospital recordings per language group.

## L2 · Language detection (S, with device priors)

Goal: nobody selects a language, and the engine is still right.

- **Priors** (combined as probabilities, updated per sentence):
  1. speaker's account languages (strongest);
  2. device and browser locale;
  3. country of the network (coarse, not GPS);
  4. the other participant's languages (in a two-person conversation the
     pair of languages is usually known after one sentence each);
  5. the conversation so far.
- **Evidence:**
  1. spoken-language identification on the first 1–2 s of each utterance
     (small audio model, CPU; candidates in [04 §2](04-models.md));
  2. recognizer confidence when decoding in each top candidate language;
  3. text language identification on the recognised text (the engine's
     `ce-speech::language`, plus lingua-rs, Apache-2.0, Rust, no model
     download).
- **Decision:** the most probable language above a threshold; if two are
  close, decode the first second in both and keep the better; if still
  uncertain, caption shows a one-tap language chip ("Hungarian? Finnish?").
- **Code-switching:** decided per segment, so a sentence mixing two
  languages is split and each part handled in its language.
- **Output:** `lang.detected {segment, language, confidence, evidence}`;
  user corrections (`lang.corrected`) raise that language's prior for the
  rest of the session and, if the user agrees, in their account.
- **Budget:** ≤ 100 ms extra at utterance start (runs in parallel with the
  first recognition chunk).
- **Gate:** per-language identification accuracy ≥ 98 % on 2 s clips for
  Tier 1 after priors; confusion pairs tracked (e.g. no/da/sv, hi/ur,
  id/ms, cs/sk, ru/uk).

## L3 · Recognition (S, D for offline)

- **Input:** speech frames + language.
- **Work:** streaming recognition with partial hypotheses and finals; words
  with timestamps and confidence; punctuation and casing.
- **Model tiers** ([04 §1](04-models.md)):
  1. CPU streaming transducer models for the highest-volume languages
     (lowest cost, lowest latency);
  2. GPU models in chunked-streaming mode for the rest (European languages
     model family; multilingual model for everything else);
  3. device models for offline packs.
- **Contextual biasing:** names in the conversation, the user's contact
  names, organisation glossary terms and place names of the current city
  ("Andrássy út", "Nyugati") are boosted in decoding (hot-word lists).
- **Output:** `asr.partial` (every ~150 ms, revisable), `asr.final` per
  segment, with word timings and confidences.
- **Budget:** first partial ≤ 250 ms after speech starts; final ≤ 150 ms
  after the endpoint.
- **Fallback:** next tier; device recognizer; "audio unclear" marker.
- **Gate:** word error rate per language on our evaluation sets (clean,
  noisy, accented, far-field), with per-language thresholds set in R0 and
  never lower than the provider baseline we replace (O-16).

## L4 · Segmentation and endpointing (S)

Deciding **when a sentence is finished** is the largest single latency lever.

- **Signals:** silence duration (acoustic), recognizer end-of-utterance,
  prosody (falling pitch, lengthening), and **semantic completeness** (is
  the text a complete clause? a small classifier on the partial text,
  per language family).
- **Policy:** adaptive: end early when the text is complete and the pitch
  falls (often 200–300 ms of silence), wait longer when the text is
  obviously unfinished ("I would like to…"). Long speech is split at clause
  boundaries so translation can start before the speaker stops
  (simultaneous mode for conferences; wait-k style policy).
- **Builds on:** the engine's continuous segmentation and finalization
  (Phase 4), the stable-prefix logic in AIR (`src/ambient/stablePrefix.ts`)
  and the pause model (`src/conversation/pauseModel.ts`), moved to Rust.
- **Output:** segment boundaries, with a stability score per prefix.
- **Budget:** median endpoint decision ≤ 300 ms after last word.
- **Gate:** premature cut rate (sentence cut in the middle) < 2 %; median
  endpoint delay measured per language.

## L5 · Meaning and protection (S)

This layer makes translation accurate and human instead of literal. It
prepares everything the translator needs and checks what comes back.

**5.1 Protection (deterministic, Rust).** Extract and lock:
numbers, money and currency, dates and times, durations, phone numbers,
emails, URLs, addresses and house numbers, product codes, personal names,
place names. They are replaced by placeholders before translation and
restored after, converted to the target locale's format (Hungarian
"25,50 €", US "$25.50", 24-hour vs 12-hour, date order). After translation
a **verifier** checks every protected item is present exactly once; a
mismatch sends the sentence to the next translation tier, and if that also
fails, the caption is marked "check this". Extends
`src/intelligence/protect.ts` (placeholders, restoration check) and
`ce-semantic` entity passes.

**5.2 Context.** A rolling window of the conversation (last N sentences of
both speakers, in both languages), the situation (shop, doctor, taxi,
business meeting: inferred from vocabulary, or set by the business
product), the relationship (strangers vs friends), the speakers' genders if
the user set them (needed for gendered grammar in many languages).

**5.3 Formality and register.** Decides formal/informal per language pair
from context, locale default and user setting. Output: a register tag for
the translator.

**5.4 Glossary.** Organisation glossary (business) and user terms; exact
terms the translator must use.

**5.5 Locale style packs (the "local and current" requirement, O-16).**
Per target locale (for example `hu-HU`, `es-MX`, `es-ES`, `pt-BR`,
`en-GB`): curated, versioned packs of everyday phrasing, current slang and
idioms with meanings, politeness conventions and "never say" lists, written
and reviewed by paid native-speaker editors, refreshed monthly (fast-moving
locales weekly). Retrieved into the translator's context by similarity to
the sentence (small embedding index per locale). Cheaper and faster to
update than retraining a model; periodic fine-tuning (LoRA adapters) folds
stable patterns into the model each quarter.

**5.6 Intent and act.** Question, request, confirmation, refusal,
greeting (`ce-semantic` acts, Phase 5, extended beyond English) so the
translation keeps the intent (a polite request stays a polite request).

- **Output:** a translation request: source text with placeholders,
  context, register, glossary hits, locale pack snippets, intent.
- **Budget:** ≤ 20 ms (all deterministic or tiny models, CPU).
- **Gate:** 100 % preservation of protected items on the number/money/name
  test suites for every language pair (hard gate); register accuracy
  measured by native reviewers.

## L6 · Translation (S, D for offline)

Cascade, chosen per sentence:

1. **Phrase cache:** exact and normalised matches for very frequent short
   phrases per pair and register ("thank you", "how much is it", "the
   bill, please"), reviewed by native editors. Microseconds, free.
2. **Fast NMT (CPU):** immediate **draft** for partials and for short, simple
   sentences; good enough for captions while the speaker is still talking.
3. **Context LLM (GPU):** the **final** translation for the finished
   sentence, with L5's context, register, glossary and locale pack;
   streamed token by token so voice can start early.

Routing rule (router in Rust, learned from evaluation data): short and
frequent → cache; simple and low-risk → NMT final; everything else, or any
sentence with protected items, questions, idioms, politeness or ambiguity →
LLM. Target: most sentences by count resolved by cache/NMT, most *hard*
sentences by the LLM (cost lever in [06](06-scale-and-cost.md)).

- **Revisions:** the draft caption is revised by the final; the voice speaks
  only the final (the engine's existing revision semantics).
- **Pivoting:** pairs without a direct model go through English only in the
  NMT tier; the LLM tier translates directly.
- **Output:** `mt.draft`, `mt.final` with provenance (tier, model version),
  confidence estimate, protected-item verification result.
- **Budget:** NMT draft ≤ 60 ms; LLM first tokens ≤ 200 ms; full short
  sentence ≤ 400 ms.
- **Fallback:** LLM → NMT → cache → "translation unavailable" (original
  shown, marked). Never the original text presented as a translation
  (existing rule DEF-C02).
- **Gate:** per pair, automatic metrics (chrF, COMET with a commercially
  usable checkpoint) plus native-reviewer MQM scores; must equal or beat
  the provider baseline before the provider is removed (O-01, O-16).

## L7 · Voice: base voice and voice shaping (D/S)

Decision O-03: **no cloning model**. Natural speech from a small voice model,
shaped toward the speaker's voice type with signal processing.

**7.1 Voice bank.** Per language, a set of base voices (small neural TTS
models, tens of MB each) covering voice types: low/mid/high pitch, male and
female presenting, younger and older. Target 6–12 voices per Tier 1
language. Where no good licensed voice exists, we **train our own small
voices** from commercially usable recordings (for example Mozilla Common
Voice, CC0) or hired voice actors with a written licence (D-11).

**7.2 Voice type (enrollment).** From the 20-second sample (or live, for
guests and AIR speakers), measured with the engine's model-free DSP
(`ce-voice` analyzer, Phase 8): median pitch and range, speaking rate,
vocal-tract length estimate (formant scale), spectral tilt (brightness),
breathiness (harmonics-to-noise), loudness dynamics. About 10–16 numbers.
Stored encrypted; never the audio.

**7.3 Shaping.**
1. Pick the closest base voice in the target language (minimises
   processing, so quality stays natural).
2. Adjust with DSP: pitch contour mapped to the speaker's median and range;
   formant scaling toward their voice size; tempo toward their speaking
   rate (without changing pitch); spectral tilt and breathiness EQ;
   loudness dynamics.
3. Methods: source-filter analysis/synthesis (WORLD-style vocoder,
   modified-BSD algorithm, reimplemented in Rust) or PSOLA plus LPC formant
   warping for the cheapest path; chosen per device capability.

**7.4 Where it runs.** On the listener's device when it can (text plus voice
numbers arrive; the device synthesises and shapes: zero server cost, lowest
latency after the text); on the server otherwise.

- **Output:** 24 kHz audio, streamed in ~200 ms chunks, with the Phase 9
  delivery contracts (sequencing, cancel, supersede).
- **Budget:** first audio chunk ≤ 120 ms after the first translated clause.
- **Honest limit:** it sounds like the same *type* of voice (pitch, pace,
  size, brightness), not recognisably the person. Stated in the product.
- **Gate:** naturalness (MOS by native listeners) within an agreed margin of
  the provider voice we replace; similarity to the speaker's voice *type*
  rated by listeners; no artefacts on extreme pitch shifts (limits enforced).

## L8 · Delivery (S/D)

- Sequencing, interruption (the listener starts speaking: translation
  fades and queues or is cancelled), supersede on correction, barge-in
  rules, half-duplex when no earbuds (the phone does not listen while it
  speaks, as AIR does today), captions timing aligned to audio.
- Builds on Phase 9 `ce-delivery` (queue, playback state, cancel,
  supersede, diagnostics) and the front end's playback controller.
- **Budget:** ≤ 60 ms jitter buffer on the listener side.

## L9 · Multi-speaker (AIR) (S)

- **Speaker change detection:** acoustic change points and turn-taking
  cues (`ce-conversation`, Phase 10, non-biometric turn assembly).
- **Within-session speaker grouping (needs owner decision D-09):** voice-type
  features clustered only inside the current AIR session, held in memory,
  never stored, never linked to a name or account, erased when AIR stops.
  This is biometric processing under GDPR, so it needs explicit consent
  from the AIR user, a clear notice, and a DPIA. Without approval, AIR
  groups by turns only and uses one voice.
- **Voices per speaker:** each group gets a different base voice from the
  bank plus shaping from that group's voice type.
- **Languages:** L2 per segment; any number of languages at once.
- **Gate:** speaker-grouping error rate on multi-speaker café and street
  recordings; language-switch accuracy.

## L10 · Vision (Lens) (D/S)

- **Device OCR first:** Apple Vision (iOS), ML Kit text recognition
  (Android): free, fast, offline for their supported scripts.
- **Server OCR:** PaddleOCR-class models (Apache-2.0) via ONNX for other
  scripts and hard cases (Arabic, Hebrew, Thai, Tamil, Telugu, handwriting).
- **Layout:** text blocks, reading order, table and menu structure; L5
  treats a menu as a menu (dish names are explained, prices protected).
- **Overlay:** the device renders translated text over the original,
  matching size and colour; live mode tracks the text as the camera moves.
- **Budget:** first overlay ≤ 700 ms after the camera is steady.
- **Gate:** character error rate per script; menu/sign test sets per Tier 1
  city.

---

## Cross-cutting

- **Consent and locality:** every adapter declares locality (device,
  server, remote provider) and the engine enforces consent before use (as
  today: remote adapters refused without `allow_remote`; voice profile
  operations require Phase 8 grants).
- **Revisions and ids:** one id per segment across L3–L8; revisions carry
  the reason (better recognition, correction, final translation).
- **Bounded everything:** queues, buffers, retries, concurrency per actor
  and per pool have hard limits (existing engine rule).
- **Observability:** every layer emits timing spans per segment (no
  content) so the latency budget is measured in production per language.
