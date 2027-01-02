# ADR-0048 — Voice bank and DSP voice shaping, no cloning (lean subset, L1)

Status: Accepted (lean launch, step L1) · Date: 2027-01-02 · Approval: the
owner chose a voice bank with shaping and no cloning model, approved the
L0 shortlist and its downloads for L1/L2 testing (D-26), espeak-ng as a
separate process (D-27), and the device voice for languages with no usable
open voice (D-28). Nothing here is deployed.

## Decision

### Voice bank
* The bank is a set of Piper (VITS) voices, one or more per language,
  listed in the catalogue `own-models.json`. Each entry has its licence,
  credit, espeak-ng voice and **measured** median pitch (f0).
* The voices come from the upstream `rhasspy/piper-voices` repository at a
  pinned revision, with sha256 checks (`scripts/fetch-own-models.sh`).
* Third-party repacks are not used. The sherpa-onnx repacks of
  hu/de/en voices are older builds fine-tuned from a different base voice
  than upstream's current files (audit `docs/platform/14-model-audit.md`
  §5.1).
* L1 test voices:

  | Voice | Language | Median f0 | Licence |
  |---|---|---|---|
  | anna | hu | 192 Hz | CC0-1.0 AND CC-BY-4.0 |
  | thorsten | de | 114 Hz | CC0-1.0 |
  | joe | en-US | 98 Hz | CC0-1.0 |
  | cori | en-GB | 199 Hz | CC-BY-4.0 |

### Runtime
* The voices run on sherpa-onnx 2.0.3 (`OfflineTtsVitsModelConfig`), the
  same statically linked library as recognition, on x86-64 and ARM64.
* A **prepare step** (`talktual-bridge --prepare-own-models`, run at image
  build) writes `<id>.sherpa.onnx` and `<id>.tokens.txt`:
  * `<id>.sherpa.onnx` is the model with sherpa's metadata appended; the
    original file is kept.
  * `<id>.tokens.txt` is the symbol table.
* The loader refuses a voice that is not prepared, or whose symbol table
  differs from its config.
* The voice's own noise and length settings and its sample rate come from
  its config and are checked.

### Phonemes
* espeak-ng runs as a **separate process**, once per clause (D-27,
  GPL-3.0, not linked). It is bounded: 4 at a time, 5 s each, and capped
  input and output sizes.
* The phonemes are NFD-normalised (so German "ç" is c + U+0327, as in
  training) for voices whose symbols include combining marks (Piper 1.0
  and later). Older voices (Piper 0.2, e.g. de_DE-kerstin, uk_UA-lada,
  sv_SE-nst) have no combining marks and one symbol for "ç"; their
  phonemes are kept as espeak-ng writes them, since decomposing would
  leave a bare "c". Then Piper 1.5's vowel clusters are merged into
  single symbols.
* Voices with other phonemes are refused: Japanese (`japanese`, e.g.
  ja_JP-kokoro), Chinese (`pinyin`, zh_CN-chaowen) and character voices
  (`text`, uk_UA-ukrainian_tts). Japanese and Chinese therefore use the
  device's voice (as in D-28) until a reading for them is built.
* The clusters matter. Without them, the recognizer heard "down" as
  "done", "go" as "both" and "brown cow" as "bronz coat"; with them, all
  correct (evidence `docs/phases/evidence/lean-l1/`).

### Multi-speaker voices
* A model with several speakers (e.g. ta_IN-google, 40 speakers; the only
  usable Tamil voice) needs the speaker named in the catalogue
  (`speaker`). There is no default: each speaker is a different person.
  Several catalogue entries may share one model, one speaker each.

### Voice choice (no cloning)
* The voice is the config's `preset` voice id if given. Otherwise it is
  the installed voice of the language nearest in pitch to the speaker's
  median f0, else the first voice of the language.
* The speaker's f0 arrives as the extension `x.talktual.target_f0_hz`.
  The app sends it only from the speaker's VoiceMirror descriptor, which
  is shared only while the speaker has opted in and is withdrawn when
  they opt out.

### Shaping (DSP)
* **Pitch.** The remaining pitch gap (at most ±4 semitones) plus the
  prosody's `pitch_shift_st` is applied by resampling to the engine's
  24 kHz. The voice's speed is corrected so the tempo stays: length ∝
  speed^-0.6, measured 0.48–0.74 across the hu, de and en voices.
* **Tempo and loudness.** `rate` sets the tempo; `energy` sets the
  loudness, with the peak kept at 0.98 and no clipping.
* **Not applied.** `pitch_range` (the voices have no control for it) and
  `style`.

### Languages without a voice (D-28)
* `speech-open` for a language the voice does not speak answers
  `bridge.voice_language`, and the app speaks that language with the
  device's voice.
* This applies to da, he, id, ko, th and tr, and to any language whose
  voice is not installed.

## Not done (L1)
* **Voices for the other languages**: L1 installs four voices for testing.
  Which voices ship is decided after the owner listens in L2.
* **Naturalness and speed**: not measured. L2 records naturalness samples
  per language and latency on the target server. The ARM64 runs so far
  were under emulation and say nothing about speed.
* **Own pronunciation**: own Rust pronunciation replacing espeak-ng is
  planned before on-device voices (S4).

## Consequences
* The listener hears a voice near the speaker's register (lower or
  higher), tempo and loudness, not the speaker's own voice. No speaker
  embedding or voice conversion model is used: the voice is shaped only
  by the coarse hints (median pitch and tempo).
* The server image gains espeak-ng (as a program, only with
  `OWN_MODELS=1`) and the voice files. The default build (`OWN_MODELS=0`)
  is unchanged.
* Each new voice needs its f0 measured and its licence recorded before it
  is added to the manifest.
