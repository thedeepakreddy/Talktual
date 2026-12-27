# talktual-bridge — Talktual ↔ Communication Engine, end to end

A local WebSocket bridge that lets **Talktual use the Communication Engine
(CE) for speech recognition**. ADR: [0024](../../docs/architecture/adr/0024-talktual-ce-bridge.md).

```
Talktual (browser)                      talktual-bridge (this computer)
 mic → AudioWorklet → PCM16 ──WebSocket──▶ PushBackend (CE audio backend)
                                           → CE capture stream (consent gate, negotiation)
                                           → Phase 3 analysis (hands-free mode)
                                           → Phase 4 recognition (sherpa-onnx Zipformer, English)
 AsrCallbacks ◀── partial / final JSON ◀── speech events
   → translation → peer → TTS (unchanged Talktual pipeline)
```

* Opt-in: Talktual uses CE only when built with `VITE_ASR_ENGINE=ce`.
  Otherwise nothing changes; the browser recognizer stays the default.
* Push-to-talk streams only while the button is held (plus Talktual's
  450 ms release tail). Hands-free mode uses CE's Phase 3 activity
  detection to split phrases.
* The bridge listens on `127.0.0.1:8091` and accepts browser connections
  only from Talktual's local origins (5173, 4173, 8080), plus any you add.
  To test from a phone it can run on Render instead (see below).
* English only (the model's language). Talktual shows a clear error for
  other languages.
* Nothing is stored, unless you start the bridge with `--log-finals` for a
  human test (see below).
* Outside the CE workspace, like `ce-asr-sherpa`: it needs Rust ≥ 1.89 and
  the native sherpa-onnx libraries.

## Human test — step by step

Verified here on Linux x86_64 with a synthetic microphone only. Your run
is the first test with a real person and a real microphone.

**1. Prerequisites:** Rust (<https://rustup.rs>), Node 20+, about 400 MB of
free disk space, and a microphone. Linux x86_64 is verified. macOS and
Windows should work (sherpa-onnx ships native libraries for them) but have
not been tested.

**2. Get the model** (approved INT8 files only, checksum-verified):

```bash
communication-engine/adapters/ce-asr-sherpa/scripts/fetch-model.sh ~/ce-models
export CE_SHERPA_MODEL_DIR=~/ce-models/sherpa-onnx-streaming-zipformer-en-2023-06-26
# only if the script printed it (Linux x86_64):
export SHERPA_ONNX_ARCHIVE_DIR=~/ce-models/native
```

**3. Start everything** (bridge, signaling server, Talktual with the CE
recognizer). The first build takes a few minutes:

```bash
communication-engine/adapters/talktual-bridge/scripts/run-talktual-ce.sh
```

**4. Talk.** Open <http://localhost:5173> in two browser windows. Start a
call in one window (language: **English**) and join from the other.
Accept the microphone sheet; it should say your voice goes to "the
Communication Engine bridge running on this computer". Hold **Push to
talk**, speak, release. Your words appear as you speak and are translated
for the other window. Hands-free mode works too.

**4b. Engine Lab: test every phase.** Open
<http://localhost:5173/#/engine> (also reachable from Settings ›
Communication Engine › Engine Lab). Press **Connect**, then hold **Hold to
talk**, or switch to **Hands-free** and press Start. The page shows, live from
the engine:

| Panel | What you can check |
|---|---|
| Phase 13 · Modalities: devices, permissions, captions, frames | only if you turn on "Run modalities" (off by default; "Show captions while they change" adds partial captions). The capture indicator says what is capturing now and ends when the test ends. Each modality's health and permission: the microphone's permission comes from your consent and the browser and cannot be set here. Devices appear by a session id and the backend family, never by name. Captions come from this session's transcript (with speaker names when "Assemble the conversation" is on). No camera or text reader ships with the engine, so the camera is **simulated**: **Describe a camera**, then **You allow the camera** and **Platform allows it** (frames are refused until both have answered), **Describe frame N** sends a frame's size, format and time (never pixels), **Send it again** is ignored as a repeat, **Unplug the camera**, **Camera fails** and **Reconnect the camera** change its health alone, and **You deny it** blocks it. **Add a text reader**, type what it "saw" and **Read the last frame** to see the text placed on the frame. **Ask for 16 kHz mono** shows what the microphone would deliver. **Stop modalities** ends the indicator while your microphone keeps running |
| Phase 11 · Memory, REWIND & sync | only if you turn on "Keep this session's memory" (off by default; choose what happens when it is full and how long records are kept). The engine keeps the session's transcripts, speakers and lifecycle events in the bridge's process memory (never on disk, never audio). When the test ends the session stays open so you can rewind it. The panel shows memory's state and counters; **Load timeline** lists every record in time order with its class and privacy class (no payloads); **Open cursor** then **Step** replays the session window by window, either as it happened (the text grows revision by revision) or as final text, with speaker names, the audio's media reference (`unavailable: not retained`), the clock map and gaps; **Back to start**, **Close cursor**. **Erase memory** or **Withdraw consent** erases it at once with a verified report; starting again or disconnecting erases it too |
| Phase 10 · Conversation | who spoke when (switch "Assemble the conversation"). One microphone gives the engine no way to tell voices apart, and it does not analyse voices, so you say who is speaking: type a name before you start (it applies from the first audio), then type another and press **Speaking now** when someone else takes the microphone (or a name button to switch back, **Nobody known**, **Clear**). The panel shows the turns (speaker, start/end, regular/interruption/backchannel, open → paused → ended, provisional → confirmed boundaries), overlaps, the speaker segments with how each was attributed, and the counters. Names are what you type, not identities, and live only for this test session |
| Phase 12 · Routing | which recognizer the engine chose and why (switch "Choose the recognizer by policy", off by default): the latest decision with the reasons per candidate, circuits, outcomes and counters. Type all three circuit numbers to use a circuit; they come from you as the host, the engine has none of its own. The bridge has one recognizer, so there is no fallback to see |
| Corrections (Phase 10) | fix the conversation while a test runs: give a segment to another name or to nobody, split it off, rename, merge or retire a speaker, or start afresh. Each correction is a new revision, marked "by correction"; one that is not allowed (a name already in use, say) is refused with the reason |
| Phase 9 · Speech output (test tones) | the delivery path from the engine to this browser: **Open test loudspeaker**, then **Speak**. You hear **test tones, not speech** (one short tone per letter; no speech model is installed). **Pause**, **Resume**, **Skip**, **Silence now**, **Cancel all**, **Interrupt with this**, **Correct the last text**; every text is listed with what became of it and how much of it was played. It needs no microphone and is independent of a test. Wear headphones when the microphone is on, too |
| Phase 8 · Voice | text only: the engine does not offer voice analysis or voice profiles through its interface, so nothing is connected |
| Phase 7 · Realtime pipeline | the stages you turned on, run as one supervised pipeline (switch "Run the stages as one pipeline"): each stage with required/optional and its state, latency, missed deadlines (type a number; the engine has none of its own), epochs. **Reset pipeline**, **Restart pipeline** (the conversation starts afresh: say again who is speaking) and **Stop pipeline**. Use Hands-free |
| Phase 6 · Translation (test output) | what the engine does around a translator (switch "Translate the transcript"): results per transcript revision, provisional → final, withdrawn, flagged, or the reason why there is none. **Scripted test output, not a real translation:** the phrasebook knows a few fixed sentences (listed under "Devices and adapters"), the echo returns your words in capitals with the language in front. The glossary check flags terms the echo does not translate |
| Devices and adapters | **List devices and adapters**: what the engine has registered for Phases 2, 5, 6 and 9, and the phrasebook's sentences |
| Phase 5 · Semantic & contextual interpretation | observations from the on-device rule adapter (switch "Interpret meaning"): numbers, quantities, money, times, dates, durations, digit sequences; references such as "it" or "then" resolved against this session's context, or left ambiguous/unresolved; the utterance's act (question, request, …) or an abstention. Each shows its status (provisional → stable → final, or retracted), epistemic kind, certainty, version and source revision. **Confirm** marks an entity as user-confirmed; **Clear context** empties the session context |
| Phase 4 · Speech recognition & language | the live transcript (committed text in bold, provisional tail muted); finals with reason, revision count, audio length and utterance language; latency percentiles, mode, drops; stream language; recognizer capabilities. **Reset recognizer** and **Abort** exercise cancellation |
| Phase 3 · Audio intelligence | voice activity, level, SNR, noise floor, usability and reasons, active conditions, closed segments (toggle with "Run audio intelligence") |
| Phase 2 · Audio capture | stream state, negotiated device/delivered format, frames, blocks, overflow, discontinuities, ring fill |
| Phase 1 · Runtime, sessions, health | runtime state, health, sessions, engine metrics (**Refresh health**) |
| CE event log | every engine event of your session, newest first, by topic, with its privacy class (transcript text is never shown in the log) |

Things worth trying:
* "set a timer for twenty five minutes", then "no I said fifteen minutes"
  (a duration that updates while you speak, then a correction);
* "the total is forty dollars", then "can you split it" (a reference
  resolved to the earlier amount); then "and twelve euros", "pay it" (now
  ambiguous);
* talking in a noisy room (quality, conditions);
* pausing mid-sentence (segments, endpoints, revisions);
* very short words like "yes" or "no" (language abstention);
* Reset while talking;
* two people sharing the microphone: type "Alice", hold to talk, then
  type "Bob" and press **Speaking now** while still holding (two turns,
  the second starting where you switched); or start without a name
  (segments stay unknown until you name someone);
* with the phrasebook into Spanish: "good evening" (translated), then
  anything else ("no coverage"); with the echo: watch the text follow you;
* with the pipeline and a deadline of 1 ms: every final is reported late,
  nothing is cancelled;
* a long text on the test loudspeaker, then **Correct the last text** with
  a shorter one while it plays: the first ends as "superseded";
* with "Run modalities" on: speak while the simulated camera is unplugged
  or failing (audio and captions carry on; only visual frames degrade),
  then deny the camera and try to describe a frame (refused).

**5. Measure (optional).** To score the test, run the bridge yourself with
the transcript log, read the sentences in
[`human-test/sentences-en.txt`](human-test/sentences-en.txt) in order (one
push per sentence), then score:

```bash
cd communication-engine/adapters/talktual-bridge
cargo run --release -- --log-finals /tmp/finals.jsonl   # instead of the bridge started by the script
# … run the signaling server and `VITE_ASR_ENGINE=ce npm run dev` as in run-talktual-ce.sh …
cargo run --release --example score_human_test -- human-test/sentences-en.txt /tmp/finals.jsonl
```

The scorer prints WER/CER, using the same normalization as the Phase 4
evaluation, and wall-clock latencies:
* first partial after the utterance opened (with push-to-talk, the clock
  starts at the press, so it includes your reaction time);
* final after release.

These are the same 10 sentences as the synthetic fixtures, so your numbers
compare directly with the TTS results in
`docs/phases/phase-4-real-asr.md` (held-out clean WER 0.121). The log
contains your transcripts: delete it when you are done.

## Run the pieces yourself

```bash
cargo run --release -- [--listen 127.0.0.1:8091] [--allow-origin http://my-host:5173] [--log-finals FILE] [--site DIR]
VITE_ASR_ENGINE=ce VITE_CE_BRIDGE_URL=ws://127.0.0.1:8091 npm run dev     # in the repository root
```

With `--site DIR` the bridge also serves the built page in that folder
(`VITE_CE_BRIDGE_URL=same-origin npm run build`), so page and engine share
one address. Then only that page and the allowed origins may connect; a
client without an `Origin` is refused.

## Test from a phone (engine on Render)

For testing without a computer. The `Dockerfile` here and `render.yaml` in
the repository root describe **one extra service** that serves the Engine
Lab and the engine together. The live site and the signaling server are not
part of it and stay as they are.

**Know this first.** Everything above keeps your voice on your own
computer. This does not: **your voice goes over the internet to Render** and
is transcribed there. The page says so. Nothing is written to disk there.
There is **no sign-in**: anyone who has the address can open the page and
use the engine (each connection sees only its own words). So delete the
service when you have finished.

1. In the Render dashboard: **New** › **Blueprint**, choose this repository
   and the branch that holds `render.yaml`, and confirm. It creates
   `talktual-engine-lab` on the free plan. (Without a Blueprint: **New** ›
   **Web Service**, the same repository and branch, Docker, and
   `communication-engine/adapters/talktual-bridge/Dockerfile` as the
   Dockerfile path, with the repository root as the build context.)
2. Wait for the build. It downloads the model (about 350 MB) and compiles
   the engine, so the first one is slow.
3. Open the service's address. It shows a small test page that connects by
   itself: tap **Start**, allow the microphone, wait for "Listening", say
   one short sentence in English, tap **Stop**. The words appear in capitals. **Show everything**
   opens the full Engine Lab (step 4b above).
4. Afterwards disconnect the Blueprint (on its own page) and then delete
   the service (its **Settings**, at the bottom). In this order: a connected
   Blueprint creates a deleted service again when it next syncs.

What to expect:
* **The free plan sleeps** after about 15 minutes without use. The next
  visit takes about a minute; the test page keeps trying for two.
* **It may be slow.** A free instance has a tenth of a processor. With that
  limit in a container here, loading the model took 30 s and the words came
  about half a second after the end of a short sentence. Render's processors
  may differ. If words come late or stop, choose a larger instance while you
  test; that costs money.
* **Only the Engine Lab is meant to be used there.** Calls need a signaling
  server, which this service does not have.
* A push to the branch does not deploy again; do that by hand (**Manual
  Deploy** on the service's page).

Tried here: the image builds (with the model put in by hand), and in a
container limited to 512 MB and a tenth of a processor the page and the real
model worked end to end in Chromium at phone size, with synthetic speech.
On Render with an iPhone the owner got words back; how good they are on a
real voice has not been measured.

## Protocol (v1)

See [`src/protocol.rs`](src/protocol.rs):
* client: `start` (lang, sampleRate, segmentation), then binary PCM16 LE
  mono frames, then `stop` or `abort`;
* bridge: `ready`, `utterance`, `partial` (committed + provisional),
  `final` (text, reason, language, durationMs), `cancelled`, `activity`,
  `warning`, `error`, `end`;
* optional diagnostics (Engine Lab): `info`, `health` and `reset`
  requests; `"diagnostics": true` adds `ce-event` (every CE event of the
  session, flattened as topic, kind, privacy and data) and a 1 s `status`
  (audio stream, analysis, recognition, metrics); `"analysis": true` runs
  Phase 3 in push-to-talk too. Clients that don't ask get exactly the
  v1 messages;
* optional semantics (Phase 5): `"semantics": true` in `start` runs CE
  semantic interpretation, whose events arrive as `ce-event`s with topic
  `semantic`; `status` gains `semantic`; `reset-context` and
  `confirm` (`observation`) requests; `end` follows the drained
  interpretation;
* optional conversation (Phase 10): `"conversation": true` in `start`
  assembles the session's transcripts into speaker segments, turns and
  overlaps (`ce-event`s with topic `conversation`); `"speaker": "Alice"`
  in `start` names who speaks from the first audio, and
  `{"type":"speaker","label":"Bob"}`, `{"type":"speaker","unknown":true}`
  or `{"type":"speaker"}` (clear) say who speaks from now on (a user
  assertion on this connection's stream); `status` gains `conversation`;
  `end` follows the conversation's final events;
  `conversation-correct` (`correction`) and `conversation-reset` requests;
* optional translation (Phase 6, **test output only**): `"translation":
  <TranslationConfig>` in `start`, with the adapter
  `ce.translate.memory` (a fixed phrasebook) or `talktual.scripted-echo`;
  results are `ce-event`s with topic `translation`; `status` gains
  `translation`; `translation-reset` and `translation-stop` requests;
  `end` follows the last result;
* optional pipeline (Phase 7): `"pipeline": {"stop":"drain"|"cancel",
  "deadlines":{…}}` in `start` runs the requested stages as one CE
  pipeline; events with topic `orchestration`; `status` gains `pipeline`;
  `pipeline-reset`, `pipeline-restart` and `pipeline-stop` requests;
* optional speech output (Phase 9, **test tones only**), a session of its
  own that needs no `start`: `speech-open` (`"audio":1`) → `speech-ready`
  (audio version, rate, channels), then `speech-say`, `speech-control`,
  `speech-status` and `speech-close`, answered by `speech`; events with
  topic `delivery`. **Audio to the browser** (audio version 1): binary
  frames of an unsigned 64-bit little-endian sample position followed by
  mono PCM16 LE; a jump in the position is silence that was not sent. A
  client that never sends `speech-open` never gets a binary frame, so the
  protocol version stays 1;
* `{"type":"catalog"}` lists devices, adapters and the phrasebook;
* optional memory (Phase 11, ADR-0037): `"memory": <MemoryPolicy>` in
  `start` (purpose, classes, retention `session` or `bounded`, `on_full`
  `stop` or `drop_oldest`) is the user's opt-in: it grants `Retention`
  consent and records the session. After a graceful `end` the session
  stays open (recording stopped) so it can be rewound; the next `start`,
  `abort` or socket close erases it. Requests `memory-status`,
  `memory-stop`, `timeline` (`query`), `rewind-open` (`request`),
  `rewind-step` (`cursor`, `step`), `rewind-seek` (`cursor`,
  `position`), `rewind-close` (`cursor`), `memory-erase` and
  `memory-revoke` answer `{"type":"memory","op":…,"result":…}` or a
  non-fatal `error`; memory events arrive as `ce-event`s with topic
  `memory` (counts only, never content); `status` gains `memory`.
* optional routing (Phase 12): `"routes": {…}` in `start` is a CE
  `RoutePolicy` for the session, in force before the recognizer starts,
  e.g. `{"prefer":["ce.asr.sherpa-zipformer"],"circuit":{"failure_threshold":3,"cooldown_ms":5000,"half_open_probes":1}}`
  (example numbers are *local-development values*; the engine and the
  bridge have no defaults for them). Decisions, circuit changes and the
  outcome arrive as `ce-event`s with topic `route`; `status` gains
  `routes`; `{"type":"routes"}` replies with the session's `RouteStatus`;
  a policy that permits no registered recognizer refuses the start with
  `route.no_eligible_route`; `end` follows the outcome. The bridge
  registers one recognizer, so there is no other route to fall back to.
* optional modalities (Phase 13, ADR-0039): `"modalities": <ModalityPolicy>`
  in `start` (`enabled` from `audio`, `visual_frame`, `ocr`, `captions`;
  `captions` `{partials, speakers}`; optional `limits`; unknown fields
  are refused) starts them before capture opens; an invalid policy
  refuses the start (`modality.invalid_policy`). Requests
  `modality-status`, `modality-stop`, `modality-source` (`spec`),
  `modality-source-state` (`source`, `state`), `modality-permission`
  (`report`, visual frames only: the audio permission comes from consent
  and the platform), `modality-submit` (`input`: frame metadata or an OCR
  result, never pixels) and `modality-negotiate` (`device`, `preference`,
  `channels`) answer `{"type":"modality","op":…,"result":…}` or a
  non-fatal `error` (`bridge.no_modalities` when not asked for). Events
  arrive as `ce-event`s with topic `modality` (OCR text and captions are
  `content`); `status` gains `modality`. The audio device is shown by a
  session id and the backend family `talktual-push`, never by name.
  Without memory the session, and its modalities, close after `end` (and
  on `abort`, the next `start` or socket close); their final events are
  not forwarded, so a client ends its capture indicator there.

## Verify

```bash
scripts/verify.sh            # fmt, clippy, protocol tests (scripted adapter), real-model tests, cargo deny
node e2e/ce-bridge.mjs       # repository root: Chromium + Talktual + bridge + real model, synthetic mic
```

## Known limits

* The model's accuracy on human speech has not been measured yet; your
  test is that measurement. On Chromium's fake microphone (a TTS fixture
  through the browser's noise suppression), it heard "train station" as
  "drain station" in some runs.
* The model loses the first words of audio that starts with speech. The
  bridge therefore gives it 300 ms of silence before every utterance
  (`src/lead_in.rs`): on 18 synthetic phrases in 4 voices, spoken at once,
  word errors fell from 0.47 to 0.21. Words spoken before the microphone is
  open are still lost, and single words are often misheard.
* The model outputs upper-case words without punctuation. Talktual shows
  them in sentence case; no punctuation is added.
* One browser tab per push opens one WebSocket and one CE session. The
  model is loaded once and shared.
* No real translation and no real speech: both need a model or provider
  that has not been approved. Until then the Engine Lab uses the scripted
  adapters above; Talktual's own pages never do.
* Six phrasebook entries are left out because the engine's fixture pairs
  them with the wrong Spanish sentence
  (`docs/phases/connection-1-10-report.md`, §5).
