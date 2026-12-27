# Connection report — Phases 1–10 in the Engine Lab

* **Status:** every capability of the engine's facade from Phases 1–10 is
  connected to the Engine Lab, or listed below with the reason why not.
  Checked with scripted adapters and in Chromium. **Not checked here:** the
  real recognizer model (it is not on this machine and was not
  downloaded), a real microphone, a real loudspeaker, other browsers.
* **Base:** `main` at `d821f81`.
* **Engine:** not changed. No new dependency, model, download or provider.
* **Test surface:** the Engine Lab only (`#/engine`). The consumer pages
  are unchanged.

## 1. What is real and what is test output

| Part | In the Engine Lab |
|---|---|
| Phases 1–5, 7, 10 | the engine's own code on your microphone and the on-device recognizer |
| Phase 6, translation | **scripted.** A phrasebook of fixed sentences, or an echo that returns your words in capitals. The engine around it (revisions, withdrawals, glossary check, limits) is real |
| Phase 9, speech | **scripted.** Test tones, one per letter. Queue, pause, correction, interruption and the audio path to the browser are real |
| Phase 8, voice | not connected (§3) |

Both scripted parts are off until you turn them on, and their switch or
panel says that the output is test output.

## 2. Audit

The facade is `crates/communication-engine/src/lib.rs`. Tests: **B** =
`adapters/talktual-bridge/tests/bridge.rs`, **P** = `tests/phases6_9.rs`
next to it, **L** = `src/engineLab/labState.test.tsx`, **F** =
`src/engineLab/phases6to9.test.tsx`.

Status: **real** = connected, real adapter. **scripted** = connected,
scripted test adapter, labelled. **blocked** = waits for an approval or a
provider. **n/a** = not applicable, with the reason.

| Phase | Capability | Bridge message | UI | Test | Status |
|---|---|---|---|---|---|
| 1 | `start`, `shutdown` | process start and Ctrl+C | — | every bridge test starts one | real |
| 1 | `create_session`, `close_session` | `start`; `stop`, `abort`, socket close | Test, Phase 1 | B `a_push_streams_…`, `concurrent_pushes_…`; P `a_closed_socket_…` | real |
| 1 | `update_consent` | `start` (capture; retention with memory) | microphone permission; memory switch | B `memory_records_…` | real |
| 1 | `subscribe` | `ce-event` | event log | B `diagnostics_expose_every_phase_…`; L | real |
| 1 | `health`, `metrics` | `info`, `health`, `status` | Phase 1, Refresh health | B `diagnostics_…`; P `a_closed_socket_…`; L | real |
| 1 | `execute`, `execute_correlated` | — | — | — | n/a: the raw form of the calls below; the bridge uses the typed ones |
| 1 | `register_module`, `capabilities`, `find_capability` | — | — | — | n/a: for code a host plugs into the engine. The bridge plugs in no module, so the list is empty |
| 1 | builder: config, clock, ids, observability; also the language identifier (4) and further adapters | — | — | — | n/a: set in host code before the engine runs. The bridge sets the config, the audio backend, the recognizer and the test adapters |
| 2 | `audio_devices` | `catalog` | Devices and adapters | P `the_catalog_…`; F | real (the browser's microphone and loudspeaker) |
| 2 | `open_capture`, `start_audio`, `close_audio` | `start`; `stop`, `abort` | Phase 2 | B `a_push_…`, `diagnostics_…` | real |
| 2 | `audio_streams` | `status.audio` | Phase 2 | B `diagnostics_…`; L | real |
| 2 | `open_playback` | `speech-open` | Phase 9 | P `speech_reaches_the_client_…` | real (path; the sound is test tones) |
| 2 | `stop_audio` | — | — | — | n/a: pauses a stream to start it again. A test opens and closes its stream; between tests the browser's microphone is off |
| 3 | `start_analysis`, `analysis_status` | `start` (`analysis` or hands-free), `status.analysis` | Phase 3 | B `diagnostics_…`; L | real |
| 3 | `start_analysis_with`, `stop_analysis` | — | — | — | n/a: the first takes an activity detector as code; analysis ends with the stream |
| 4 | `start_recognition`, `recognition_status` | `start`, `status.recognition` | Phase 4 | B `a_push_…`, `diagnostics_…`; L. Real model: three ignored tests in B | real |
| 4 | `reset_recognition` | `reset` | Reset recognizer | B `diagnostics_…`; L | real |
| 4 | `recognizers` | `info` | Phase 4 capabilities | B `diagnostics_…`; L | real |
| 4 | `stop_recognition` | — | — | — | n/a: recognition ends with the stream, after its last final |
| 5 | `start_semantics`, `semantic_status` | `start` (`semantics`), `status.semantic` | Phase 5 | B `semantics_interpret_…`; L | real (on-device rules) |
| 5 | `reset_semantic_context` | `reset-context` | Clear context | B `semantics_interpret_…`; L | real |
| 5 | `confirm_observation` | `confirm` | Confirm | P `a_confirmed_observation_…` (new); L | real |
| 5 | `semantic_adapters` | `catalog` | Devices and adapters | P `the_catalog_…`; F | real |
| 5 | `stop_semantics` | — | — | — | n/a: ends with the stream |
| 6 | `start_translation`, `translation_status` | `start` (`translation`), `status.translation` | Phase 6 | P `the_phrasebook_…`, `translation_is_opt_in_…`; F | scripted |
| 6 | `reset_translation`, `stop_translation` | `translation-reset`, `translation-stop` | Reset / Stop translation | P `the_echo_…`; F | scripted |
| 6 | terminology profile | `translation.terminology` | Check against the glossary | P `a_translation_is_checked_…`; F | scripted |
| 6 | `translation_adapters` | `catalog` | Devices and adapters | P `the_catalog_…`; F | scripted |
| 6 | real machine translation | — | — | — | **blocked:** needs approval to download a model (`phase-6-report.md` recommends OPUS-MT) |
| 7 | `start_pipeline`, `pipeline_status` | `start` (`pipeline`), `status.pipeline` | Phase 7 | P `a_pipeline_runs_…`, `an_optional_stage_…`, `pipeline_deadlines_…`; F | real |
| 7 | `reset_pipeline`, `restart_pipeline` | `pipeline-reset`, `pipeline-restart` | Reset / Restart pipeline | P `a_pipeline_runs_…`, `the_conversation_follows_…`; F | real |
| 7 | `stop_pipeline` | `pipeline-stop` | Stop pipeline | P `pipeline_stop_ends_…`; F | real |
| 8 | voice analysis, profiles, comparison | — | Phase 8 (text only) | F `says that voice (Phase 8) is not connected…` | **blocked:** the facade has no voice call (D5 deferred); see §3 |
| 9 | `start_speech_output`, `speech_output_status`, `stop_speech_output` | `speech-open`, `speech-status`, `speech-close` | Open / Close test loudspeaker | P `speech_reaches_…`, `speech_and_recognition_…`; F | scripted |
| 9 | `deliver_speech` | `speech-say` | Speak, Interrupt with this, Correct the last text | P `speech_is_paused_…`; F | scripted |
| 9 | `control_delivery` | `speech-control` | Pause, Resume, Skip, Silence now, Cancel all | P `speech_is_paused_…`; F | scripted |
| 9 | `synthesizers` | `catalog` | Devices and adapters | P `the_catalog_…`; F | scripted |
| 9 | real speech | — | — | — | **blocked:** B-1, needs an approved engine or model |
| 9 | `voice_use_authorizer`, profile voices | refused by the bridge | — | P `a_client_cannot_choose_a_voice` | **blocked:** B-2, Phase 8 policy |
| 10 | `start_conversation`, `conversation_status`, `stop_conversation` | `start` (`conversation`), `status.conversation`, `stop` | Phase 10 | B `a_conversation_attributes_…`; L | real |
| 10 | `assert_speaker` | `speaker` | Speaking now, Nobody known, Clear, name buttons | B `a_conversation_…`; L | real |
| 10 | `correct_conversation`, `reset_conversation` | `conversation-correct`, `conversation-reset` | Corrections (Phase 10) | P `a_conversation_can_be_corrected_…`; F | real |
| 10 | `submit_speaker_evidence` | — | — | — | **blocked:** A-1. It takes evidence from a provider that tells voices apart; there is none, and one microphone gives no other evidence |

Two test hooks (`test_…`) exist only in the engine's own test build.
Phases 11 and 12 were connected before and are not part of this audit; one
Phase 12 call, `capability_descriptors`, has no bridge message.

## 3. Phase 8 (report only)

`ce-voice` is a library of its own. Neither the facade nor its events
mention voice: runtime integration (D5, "Phase 8R" in
`phase-8-handoff.md`) is deferred. There is no consent-gated,
non-biometric path to connect, so nothing was added. The Lab has a short
text that says so, without a control.

## 4. What was wired

| Phase | Added |
|---|---|
| 1–5, 10 | Used end to end in a browser. Faults found and fixed: the lists of finals and segments mixed up entries of two tests with the same number (a React key clash); long topic names ran into the next column of the event log; the reason for a failed connection disappeared at once. `confirm` had no test over the socket and now has one |
| 6 | `start` option, two requests, `status.translation`; phrasebook, echo, glossary check; switch and panel |
| 7 | `start` option, three requests, `status.pipeline`; stages, latency, missed deadlines, epochs; switch and panel |
| 9 | a speech output per connection with its own session; versioned audio to the browser; panel and Web Audio player |
| 10 | corrections and reset; section "Corrections (Phase 10)" |
| 2, 5, 6, 9 | `catalog`; section "Devices and adapters" |

**Audio to the browser** (audio version 1; protocol version stays 1): a
binary frame is the position of its first sample (u64, little-endian)
followed by mono PCM16 LE at 24 kHz. Silence is not sent; the position
jumps. "Played" in the engine means handed to the browser's socket; the
browser's own buffer (about 0.12 s) comes on top. Details: header of
`adapters/talktual-bridge/src/protocol.rs`.

**Restart and conversation.** A restarted pipeline counts utterances from
0 again. The conversation knows utterances by number, took the new ones for
the old ones and ignored them until the count had caught up. The bridge now
starts the conversation afresh after a restart, so the speaker has to be
named again.

## 5. Findings in the engine (nothing changed)

1. **Wrong pairs in the translation fixtures.**
   `fixtures/translation/memory.json` and `corpus.json` pair three English
   sentences with the Spanish of other sentences, in both directions (ids
   `par-enes-dev-01/02/04` and `par-esen-dev-01/02/04`):

   | English | Paired with | Which means |
   |---|---|---|
   | Where is the bathroom, please? | ¿Dónde está la estación de tren? | Where is the train station? |
   | I lost my phone on the train this morning | Perdí mi cartera en el autobús esta mañana | I lost my wallet on the bus this morning |
   | We are going to the museum after lunch | Vamos al mercado después de comer | We are going to the market after lunch |

   `phase-6-evaluation.md` lists loose references as a limit, but these
   are wrong, so its scores do not hold for these sentences. The French and German
   pairs are right. The bridge leaves the six out, so the Lab says "no
   coverage" instead of something wrong.
   *Proposal:* correct the six entries and run the Phase 6 evaluation again.
2. **Restart and conversation** (§4). The bridge works around it by
   dropping the conversation so far. The captions of Phase 13 have the same
   fault, and the bridge does not work around it: after **Restart
   pipeline** captions stay away until the new count passes the old one
   (measured: 8 finals, 4 captions). *Proposal:* let both tell utterances of
   different recognition generations apart, so that a restart keeps them.
3. **Confirming an unknown observation** gets no reply: the engine accepts
   the request and drops it in the worker. Harmless in the Lab.

## 6. Checks

On Linux x86_64 with Rust 1.97.0, on the last commit that changes code:

| Check | Result |
|---|---|
| `npm run lint` | passes |
| `npx vitest run` | 604 passed, 0 failed, 0 skipped (36 files) |
| `npm run build` | passes |
| `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` (bridge) | pass |
| `cargo test` (bridge) | 38 passed, 0 failed, 3 ignored |
| `cargo test --release` (bridge) | 38 passed, 0 failed, 3 ignored |
| `cargo test --release --test bridge -- --ignored` (real model) | 3 passed, 0 failed |
| `cargo deny check` (bridge) | passes |

The numbers include Phase 13, merged from `main`, and the hosted test
service (bridge README, "Test from a phone"). Before that, this work alone
took vitest from 561 to 583 and the bridge from 9 to 29.

The three ignored tests need the real recognizer model; it was downloaded
later, with the owner's consent, to find out why the first words of a
sentence were lost (bridge README, "Known limits"). The engine's own
`scripts/verify.sh` was not run, because this work did not change the engine.

**In a browser.** The buttons and results of §9 were also checked in
Chromium, with its built-in fake microphone and a small test program around
the bridge library that used a scripted recognizer in place of the model
(not in the repository). The page reported no error. This cannot show what
depends on a person speaking: recognition itself, and phrases separated by
pauses (step 3). Sound was checked by measuring what the page plays, not by
ear. The commands under "Prepare" and "Start" were not run as written,
because the model was not here then.

## 7. Known limits

* The real recognizer writes words in capitals, and numbers as words.
  Phrasebook sentences with digits ("We need 2 rooms for 3 nights") will
  therefore not match speech.
* The bridge binary needs the recognizer model to start, also for the
  parts that do not use it (Phase 9).
* On a narrow phone screen the event log's topic selector is wider than
  the page. That was so before; the new panels fit.
* An older bridge does not know the new messages and answers
  `bridge.bad_message`. Build the bridge again after an update.

## 8. Open decisions for the owner

| Decision | Unblocks |
|---|---|
| Approve a translation model (Phase 6; OPUS-MT recommended) | real translation in Phase 6 |
| Approve a speech engine or model (B-1) | real speech in Phase 9 |
| Runtime integration of voice (D5 / Phase 8R), and under which consent | anything of Phase 8; then B-2 |
| Speaker evidence from voices (A-1) | speakers without typing names |
| Correct the six wrong sentence pairs (§5) | a trustworthy Phase 6 score |
| Consumer Rewind (D-14) | unchanged here |

## 9. Test it yourself

**Prepare (once).** Rust from <https://rustup.rs>, Node 20 or newer, about
400 MB of disk. In the repository:

```bash
communication-engine/adapters/ce-asr-sherpa/scripts/fetch-model.sh ~/ce-models
export CE_SHERPA_MODEL_DIR=~/ce-models/sherpa-onnx-streaming-zipformer-en-2023-06-26
# only if the script printed it (Linux x86_64):
export SHERPA_ONNX_ARCHIVE_DIR=~/ce-models/native
npm ci
```

**Start.** Two terminals, both in the repository. The `export` lines above
are needed in the first one.

```bash
# terminal 1: the bridge (the first build takes a few minutes)
cd communication-engine/adapters/talktual-bridge && cargo run --release
# terminal 2: the web app
npm run dev
```

Open <http://localhost:5173/#/engine>. Wear headphones: the test tones
would otherwise reach the microphone. Press **Connect**.
*You see* "Connected · 1 recognizer(s) registered".

**1 · Runtime.** Press **Refresh health**. *You see* runtime "running",
health "healthy".

**2 · Audio capture.** Choose **Push to talk**, hold **Hold to talk**, say
"set a timer for ten minutes", release. *You see* the stream go to
"running" and then "closed", your microphone's format, frames counting up,
and 0 overflow frames. Then press **List devices and adapters** in "Devices
and adapters". *You see* the browser microphone and speaker, and the
adapters.

**3 · Audio intelligence.** Choose **Hands-free**, press **Start
listening**, speak, pause, speak. *You see* "Voice activity" and "No
activity" alternate, the level move, and a closed segment per phrase.
Press **Stop listening**.

**4 · Speech recognition.** Start again and speak. *You see* words appear
while you speak and a final line after each pause. Press **Reset
recognizer** while you speak. *You see* that utterance struck through,
"cancelled (reset)", and the next one recognized normally.

**5 · Meaning.** With "Interpret meaning" on, say "the total is forty
dollars", then "can you split it". *You see* an amount of 40 dollars and a
reference that points to it. Press **Confirm** on the amount: it becomes
"user confirmed fact". Press **Clear context**: 0 context items.

**6 · Translation (test output).** Press **Stop listening**. Turn on **Translate the
transcript**, leave **Phrasebook** and **Spanish**, start, and say "good
evening". *You see* "Buenas noches". Say anything else: "no translation (no
coverage)". Stop again, choose **Scripted echo**, turn on **Check against the
glossary**, start, and say "call room service". *You see* "[es] CALL ROOM
SERVICE" grow while you speak, then a final flagged "term missing". Try
**Reset translation** and **Stop translation**: transcripts go on without
it.

**7 · Pipeline.** Stop again. Turn on **Run the stages as one pipeline** and type
1 as the deadline. Start hands-free and speak. *You see* the stages
"running", recognition and analysis required and the others optional,
latency, and missed deadlines (1 ms cannot be met; nothing is cancelled).
**Reset pipeline**: the reset count goes up. **Restart pipeline**: the
epoch goes up, listening goes on, the conversation starts afresh. **Stop
pipeline**: the test ends.

**8 · Voice.** *You see* a text that says it is not connected. There is
nothing to click.

**9 · Speech output (test tones).** Press **Open test loudspeaker**, then
**Speak**. *You hear* short beeps, one per letter, **not speech**. *You
see* "Text 1 … completed". Now type a long sentence and press **Speak**;
while it plays, try **Pause** and **Resume**; or type a short text and
press **Correct the last text** (the first ends as "superseded") or
**Interrupt with this** ("interrupted"); **Skip**; **Cancel all**. Press
**Close test loudspeaker**.

**10 · Conversation.** With no test running, turn on **Assemble the
conversation**, type "Alice" under "Who is speaking", start hands-free,
speak. Type "Bob", press **Speaking now**, speak. *You see* a turn for each
name. In **Corrections (Phase 10)** choose a segment, type "Carol", press
**Reassign segment**: "Carol by correction". Choose a speaker, type a name
that is already in use, press **Rename speaker**: refused, with the reason
in the message at the top. **Start the conversation afresh**: the list
starts again and nobody is named.

If **Connect** fails, the bridge is not running or was started for another
address; the page says so. To stop everything, press Ctrl+C in both
terminals.
