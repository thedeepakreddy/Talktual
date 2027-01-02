# Lean launch L2 — evidence

Step L2 of `docs/platform/13-lean-launch.md` measures the own models. This
folder holds **L2.3, how many people at once on 4 cores**, and the checks
of the changes that measurement led to. Translation quality (L2.1) and the
voice samples (L2.2) are reported separately.

All runs were made on 2027-01-02 (UTC) in an x86-64 Linux container: 4
cores, 15 GB of memory, no GPU, shared with nothing else during the load
runs. It is not the target server; the numbers show the shape of the limits,
not the production figures.

## How the load was made

`e2e/engine-load.mjs` plays N people against a real bridge (release build,
`--own-models ~/own-models --own-preload en,hu`, 127.0.0.1, no network in
between). Each person does what the app does in a call:

* a text session (`input: "text"`, the browser's recognizer stands in)
  with `talktual.default` translation, own models only (no cloud);
* a speech session with the own voice (`talktual.default`);
* per phrase: translate (time to `translated`), then speak it (time to the
  first audio frame, and until the delivery ends).

Phrases are 16 everyday sentences, English to Hungarian (one direction),
with pauses averaging 8 s (`--think 8`, exponential) or none (`--think 0`,
saturation). Each step runs 45–60 s. Memory and CPU are read from
`/proc/<bridge pid>`.

Not shown here: network latency, real browsers and microphones, sessions
whose audio the engine's recognizer hears (limited to 8, see below), the
target server's CPU, long-running stability.

## What it found, and what changed

1. **The engine's defaults are for one person's device.** At most 4
   translation streams, 8 audio streams, 8 speech outputs (a constant),
   8 recognitions: the fifth person could not start
   (`translation.capacity_exhausted`), then the ninth
   (`speech.capacity_exhausted`: text sessions use a recognition place
   too). `load-before-limits.txt`.
   * The bridge now sets 256 sessions, 64 recognitions, 64 translation
     streams, 64 audio streams and 64 speech outputs
     (`adapters/talktual-bridge/src/lib.rs`, `engine_config()`).
   * The number of speech outputs is an engine setting now,
     `delivery.max_outputs` (1..=256, default 8), no longer a constant.
   * The sessions the bridge's own recognizer hears (audio input) are
     limited to 8 by the bridge (`MAX_AUDIO_RECOGNITIONS`; the next is
     refused with `bridge.recognizer_busy`). Text sessions are not.
   * Each person holds two audio streams (the text session's clock and the
     voice's playback), so 64 streams is **32 people per bridge**; the
     33rd is refused with `audio.stream_limit` (the engine's maximum).
2. **A translator that waited too long lost the person's translation,
   silently.** One direction translates one sentence at a time. Under
   load, or while a direction loaded on first use, a request could wait
   longer than the engine's stall limit (5 s). The engine then gave up on
   that person's translation stream, and the bridge said nothing: the
   person waited for answers that never came (`load-think0-before-fix.json`:
   "translation timeout", the script's 30 s, at 16 and 32 people; only 11
   sentences a minute were translated at 32).
   * The own translator now bounds every wait by the stream's budget and
     answers "not in time" (an error of category `Timeout`); a first load
     runs in the background. The engine reports that phrase
     `untranslated` (`timeout`) and the stream goes on (ADR-0047 "Time").
   * The bridge now tells a text session when the engine gives up on its
     translation: a fatal `error` and `end`, so the app reconnects.

## Results after the changes

Realistic pace (`load-think8.json`, a phrase about every 8 s per person):

| People | Phrases/min | Translate p50 / p95 / max (ms) | First audio p50 / p95 (ms) | Not translated | Bridge memory | CPU (cores) |
|---:|---:|---|---|---|---:|---:|
| 1 | 7 | 276 / 366 / 366 | 137 / 208 | 0 | 1.9 GB* | 0.10 |
| 8 | 28 | 308 / 731 / 826 | 157 / 218 | 0 | 1.9 GB | 0.50 |
| 16 | 89 | 463 / 1,073 / 1,444 | 149 / 218 | 0 | 1.9 GB | 1.18 |
| 24 | 104 | 534 / 1,690 / 2,459 | 159 / 219 | 0 | 1.9 GB | 1.41 |
| 32 | 136 | 1,233 / 2,354 / 2,864 | 166 / 226 | 4 (timeout) | 2.0 GB | 1.84 |

\* Includes the German direction and voice, loaded by a first-use check
before this run. With English and Hungarian only, the bridge used
1.2–1.3 GB (`load-think8-before-fix.json`).

Saturation (`load-think0.json`, no pauses): 8 people, 167 phrases a minute
(p95 1.2 s); 16 people, 200 a minute, 13 answered "not in time"; 32 people,
186 a minute, 298 answered "not in time". Every phrase was answered within
3.0 s, and translation went on for everyone.

Before the change, at the realistic pace (`load-think8-before-fix.json`),
32 people gave p95 4.1 s (max 4.9 s).

Two directions at once (`load-mixed-hu.json`, `load-mixed-de.json`:
English to Hungarian and English to German, 8 people each, no pauses): 296
phrases a minute together (p95 1.6 s and 1.5 s), one answered "not in
time", on 3.3 cores and 2.0 GB (before the change: 283). One direction uses
about 2 cores (the model's matrix work is multi-threaded); several
directions share the 4 cores.

### What one 4-core bridge holds

* **Connected:** 32 people (two audio streams each).
* **One language pair, everyone speaking about every 8 s:** about 16
  people with translation p95 ≈ 1.1 s and first audio p95 ≈ 0.2 s; 24 at
  p95 1.7 s. At 32, answers stay within 3 s and a few phrases come back
  untranslated ("not in time").
* **Several language pairs:** they run side by side until the cores are
  busy (about twice the phrases of one pair).
* The voice is not the limit: first audio stayed near 0.2 s at every step.

## Files

| File | What it shows |
|---|---|
| `load-before-limits.txt` | the two runs with the engine's defaults, then with the first limits |
| `load-think8-before-fix.json`, `load-think0-before-fix.json` | with the limits set, before the translator's time bounds |
| `load-mixed-hu-before-fix.json`, `load-mixed-de-before-fix.json` | two directions at once, before the time bounds |
| `load-think8.json`, `load-think0.json` | after the time bounds |
| `load-mixed-hu.json`, `load-mixed-de.json` | two directions at once, after the time bounds |
| `engine-verify.txt` | `scripts/verify.sh` for the engine workspace: every step passed; its last step (cargo-deny) could not run, as it is not installed here (CI runs it) |
| `engine-msrv.txt` | the workspace checks with the declared MSRV, Rust 1.85 |
| `own-models-ci.txt` | the CI job for `ce-own-models`: fmt, clippy (warnings denied), tests (including `translate_limits`: slow first load, busy direction, failed and panicking loads, one load at a time, a long text out of time; and the L2.1 fixes: punctuation normalization, tied-weight aliases), the real espeak-ng test |
| `bridge-ci.txt` | the CI job for the bridge: fmt, clippy, tests (including the audio-session limit and a stalled translation ending the session with a fatal error), the scripted bridge build |
| `web-lint.txt` | the app's typecheck (the load script is plain JavaScript) |
| `web-vitest.txt`, `server-tests.txt` | the app's unit tests and the signalling server's tests |
| `web-e2e.txt` | every browser suite (`npm run test:e2e`) against the changed bridge (run before a last one-line fix in the bridge: a session kept for its memory now frees its recognizer place at its stop; `bridge-ci.txt` was run after it) |
| `own-real-e2e.txt` | the app in Chromium with the **real** own models (Hungarian and English pages), local only |

The new tests were also checked against the old behaviour: with the
bridge's fatal error switched off, the stalled-translation test fails after
waiting 20 s for an answer.
