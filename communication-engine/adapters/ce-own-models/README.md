# ce-own-models — Talktual's own translation and voice

Engine adapters for the lean launch, step L1. The plan is
`docs/platform/13-lean-launch.md`; the licence audit is
`docs/platform/14-model-audit.md`. This crate is outside the engine
workspace, with its own lockfile and `deny.toml`, like `ce-asr-sherpa`
(ADR-0023).

| Adapter | Id | What it is | ADR |
|---|---|---|---|
| Translation | `talktual.own` | OPUS-MT (Marian) on candle, pure Rust, CPU; other pairs run through English | [0047](../../docs/architecture/adr/0047-translation-cascade-and-verifier.md) |
| Voice | `talktual.own` | Piper voices on sherpa-onnx, phonemes from espeak-ng (a separate process), shaped to the speaker's pitch and tempo; no cloning | [0048](../../docs/architecture/adr/0048-voice-bank-and-dsp-shaping.md) |

The bridge (`adapters/talktual-bridge`) puts them behind the name
`talktual.default`, which the app asks for.

## Status

**Testing only.** Decision D-26 approves the downloads for L1/L2 testing.
Nothing goes to production before L3 and the owner's test. The default
server image is built without them (`OWN_MODELS=0`).

Measured so far:
* Translation and voice work with the real models on x86-64, and on an
  ARM64 build under emulation.
* All tests pass with stub models, including CI.

Not yet measured: quality per language, voice naturalness, speed on the
target server (all L2).

## Modules

* `catalog`: which directions and voices are installed
  (`own-models.json`).
* `spm`: SentencePiece unigram tokenizer.
* `legacy_pth`: reader for the older `.pth` weight files.
* `marian`: one OPUS-MT direction on candle.
* `translate`: the translator (pivot, bounded cache, sentence by
  sentence, first loads in the background, every wait bounded by the
  stream's budget: see ADR-0047 "Time").
* `phonemize`: espeak-ng as a bounded child process, once per clause.
* `piper`: Piper voice config, NFD and vowel clusters, and the prepare step
  for sherpa-onnx.
* `dsp`: resampling, pitch shift, loudness, pitch estimate.
* `voice`: the synthesizer (voice choice by pitch, shaping, streaming
  sentence by sentence).

## Models

```sh
scripts/fetch-own-models.sh ~/own-models       # pinned revisions, sha256-checked
talktual-bridge --own-models ~/own-models --prepare-own-models
```

The fetch script writes the catalogue with each file's licence and credit.
Models are never committed. The voice step also needs `espeak-ng`
installed as a program (D-27: GPL-3.0, run as a separate process, not
linked).

## Tests

```sh
export SHERPA_ONNX_ARCHIVE_DIR=~/ce-models/native   # ../ce-asr-sherpa/scripts/fetch-model.sh
cargo fmt --check
cargo clippy --release --all-targets --locked -- -D warnings
cargo test --release --locked                      # stub models: no model files, no network
cargo test --release --locked --test phonemize -- --ignored real_espeak_ng
```

Try the real models locally:

```sh
cargo run --release --example translate -- ~/own-models en hu <<< "Where is the station?"
echo "Hol van az állomás?" | cargo run --release --example speak -- ~/own-models hu out.wav
```

From the repository root, `node e2e/engine-own-real.mjs` runs the whole
app with the real models: a Hungarian guest and an English host in a call.
It is local only, not CI.

## Credits (installed for testing)

Attribution is required for the CC-BY voices wherever they are heard. The
app shows them in Settings → Credits and licences: the server reads the
catalogue that the bridge runs (`OWN_MODELS_CATALOG`, set by
`deploy/engine/start.sh`) and serves `/api/credits`. A catalogue entry
without a licence or credit makes the page say the list is incomplete; it
never shows a shorter list as complete.

| Model | Licence | Credit |
|---|---|---|
| OPUS-MT en-hu, hu-en, en-de, de-en | Apache-2.0 | Helsinki-NLP, OPUS-MT (Tiedemann and Thottingal, 2020) |
| Piper voice hu_HU-anna-medium | CC0-1.0 AND CC-BY-4.0 | dataset: OHF-Voice voice-datasets (CC0); base model hifi_tts_92: Hi-Fi Multi-Speaker English TTS Dataset, NVIDIA Corporation (CC BY 4.0) |
| Piper voice de_DE-thorsten-medium | CC0-1.0 | Thorsten-Voice dataset by Thorsten Müller (CC0); base model rdh (CC0) |
| Piper voice en_US-joe-medium | CC0-1.0 | dataset: OHF-Voice voice-datasets (CC0); base model rdh (CC0) |
| Piper voice en_GB-cori-medium | CC-BY-4.0 | the voice of Cori Samuel (LibriVox reader 92), Hi-Fi Multi-Speaker English TTS Dataset, NVIDIA Corporation (CC BY 4.0) |

Native libraries: sherpa-onnx 2.0.3 and ONNX Runtime (Apache-2.0 and MIT),
statically linked (ADR-0023).
