# Testing Talktual and the Communication Engine end to end

Three ways to test, from quickest to most real. All of them run on your own
computer. Nothing is deployed and nothing leaves the machine.

* **Prerequisites.** Rust (<https://rustup.rs>), Node 20+ and the
  repository on the candidate commit.
* **Paths.** Commands run from the repository root unless a step says
  otherwise.

## Part A — every engine phase in the browser, no model needed (about 10 minutes)

This is the scripted bridge.
* **Real:** the engine, the bridge, the Engine Lab and the API.
* **Scripted:** the recognizer always "hears" *hello world again*; the
  translator echoes; the loudspeaker plays tones.

1. Start the scripted bridge (first build: a few minutes):

   ```bash
   cd communication-engine/adapters/talktual-bridge
   cargo run --example scripted_bridge
   ```

   Wait for `listening on ws://127.0.0.1:8091`.

2. In a second terminal, start the web app:

   ```bash
   npm ci
   ```

   ```bash
   npm run dev
   ```

3. Open <http://localhost:5173/#/engine> (Chrome or Edge). The bridge
   address is already `ws://127.0.0.1:8091`. Click **Connect**: the page
   says "Connected · 1 recognizer".
4. Choose **Hands-free**. Turn on every switch: audio intelligence,
   meaning, translation (pick **Scripted echo**), pipeline, conversation,
   memory, routing and modalities. Type a name in **Who is speaking**.
5. In the **Phase 14** panel, click **Connect to the API**.
6. Click **Start listening** and allow the microphone. Then, in the
   Phase 14 panel, click **Refresh** and **Follow** on the Lab recognition.
   Speak for two seconds, then click **Stop listening**.
7. What you should see:

   | Panel | Expected |
   |---|---|
   | Phase 4 | the final "hello world again" (scripted) |
   | Phase 5 | a meaning observation |
   | Phase 6 | `[es] HELLO WORLD AGAIN` |
   | Phase 7 | "Epoch 1 ended" |
   | Phase 10 | a turn under the name you typed |
   | Phase 12 | `Decision 0: success · 1 attempt(s) · ce.asr.scripted` |
   | Phase 13 | the caption |
   | Phase 14 | `Heard: “hello world again”` on the stream |

8. Phase 11:
   1. The panel says "stopped, kept". Click **Load timeline**, then
      **Open cursor**, then **Step** until the rewound transcript appears.
   2. Click **Erase memory**: it says "verified empty".
9. Phase 9: click **Open test loudspeaker**, type text, and click
   **Speak**. You hear tones, and it says "Played to the end".
10. Click **Disconnect**. The Phase 14 stream ends with "session closed".

The automated version of steps 3–10 is `node e2e/ce-lab.mjs`. It needs
`cargo build --example scripted_bridge` first; see Part C.

## Part B — real speech with the real model (about 30 minutes, first time)

This is the test that matters most before any release, and it has not been
run at this candidate (`risks.md` R-1).

1. Fetch the approved model (INT8, checksum-verified):

   ```bash
   communication-engine/adapters/ce-asr-sherpa/scripts/fetch-model.sh ~/ce-models
   ```

   ```bash
   export CE_SHERPA_MODEL_DIR=~/ce-models/sherpa-onnx-streaming-zipformer-en-2023-06-26
   ```

   If the script printed a `SHERPA_ONNX_ARCHIVE_DIR` line (Linux x86_64),
   export that too.

2. Start the bridge, the signaling server and Talktual together:

   ```bash
   communication-engine/adapters/talktual-bridge/scripts/run-talktual-ce.sh
   ```

3. Consumer flow:
   1. Open <http://localhost:5173> in two windows. Start a call in one
      (English) and join from the other.
   2. Accept the microphone sheet; it names the bridge on this computer.
   3. Hold **Push to talk** and speak.
   4. Your words appear, are translated and reach the other window.
4. Engine Lab with the real model: open <http://localhost:5173/#/engine>
   and repeat Part A from step 3. Now the transcript is what you actually
   said.
5. Please note for the decision record:
   * what you said and what was recognised;
   * how long finals took;
   * your browser and operating system;
   * anything that looked wrong.

The bridge README ("Human test — step by step") has more detail and the
scoring tool for a recorded session.

## Part C — the automated suites

```bash
communication-engine/scripts/verify.sh
```

That runs every engine gate (about 25 minutes). Then the bridge tests:

```bash
cd communication-engine/adapters/talktual-bridge && cargo test
```

The web app checks:

```bash
npm run lint && npx vitest run && npm run build
```

The browser tests on the scripted bridge (Chromium):

```bash
(cd communication-engine/adapters/talktual-bridge && cargo build --example scripted_bridge)
```

```bash
node e2e/ce-lab.mjs
```

```bash
node e2e/ce-api.mjs
```

The performance probe:

```bash
(cd communication-engine/adapters/talktual-bridge && cargo build --release --example scripted_bridge)
```

```bash
node e2e/ce-perf.mjs
```

The candidate identity:

```bash
communication-engine/scripts/candidate-identity.sh
```

`e2e/ce-bridge.mjs` is the browser test with the real model. It needs
`CE_SHERPA_MODEL_DIR` and the signaling server's packages.
