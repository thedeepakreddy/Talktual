# Operations: configuration, health, runbooks, rollback (CE-P15-R008)

* **Scope.** Running the candidate on one computer for testing. Nothing
  here authorizes a deployment (A-7).
* **What there is.** No server, container, cloud or production
  configuration. The only state is process memory.

## Configuration

### Bridge (`talktual-bridge`, or the `scripted_bridge` example)

| Setting | Default | Notes |
|---|---|---|
| `--listen ADDR` | `127.0.0.1:8091` | Keep a loopback address (`security-privacy.md` S-1, S-2) |
| `--allow-origin ORIGIN` (repeatable) | localhost and 127.0.0.1 on 5173, 4173, 8080 | Adds to the defaults |
| `--log-finals FILE.jsonl` | off | Writes transcript text to disk; for scoring a human test only |
| `--print-config` | — | Prints the effective settings and exits; their SHA-256, without the final newline, is the configuration fingerprint (ADR-0041) |
| `CE_SHERPA_MODEL_DIR` (env) | — | Required by the real bridge; the scripted example ignores it |
| `SHERPA_ONNX_ARCHIVE_DIR` (env) | — | Only where `fetch-model.sh` prints it (Linux x86_64 native libraries) |
| `--own-models DIR` / `CE_OWN_MODELS_DIR` (env) | off | Talktual's own translation and voices (ADR-0047, ADR-0048) |
| `--own-preload LANGS` / `CE_OWN_PRELOAD` (env) | none | Loads these languages' voices and their directions to and from English at start-up. Set it to the languages people will use: a direction loaded on first use must be ready within half of the phrase's budget (2.5 s with the app's settings), or that first phrase comes back untranslated (`timeout`) and the next one is translated |

The engine settings the bridge uses are `engine_config()` in
`adapters/talktual-bridge/src/lib.rs`:

* the defaults of `EngineConfig` v1;
* a 5 s capture ring;
* sized for several people at once (lean launch L2): 256 sessions, 64
  recognitions, 64 translation streams, 64 audio streams and 64 speech
  outputs. The engine defaults (64, 4, 4, 8, 8) refused the fifth person
  translating.
* Text sessions (the browser recognizes) use a recognition place without
  a model. The sessions the bridge's own recognizer hears (audio input)
  are limited by the bridge to `MAX_AUDIO_RECOGNITIONS` (8); the next one
  is refused with `bridge.recognizer_busy`.
* Each person holds an audio stream per text session and one for speech,
  so 64 audio streams is about 32 people with one language pair each.

The API settings are `api_config()`:

* the local principal for project `local`;
* no credentials;
* a 64 KiB frame limit;
* no quotas.

* **Routing numbers.** The bridge adds no circuit, retry or budget values
  of its own (U-2). A route policy applies only when the Lab sends one, and
  any circuit numbers in it are the ones the person types into the Phase 12
  panel.
* **Changing a setting.** It changes the fingerprint, which makes a new
  candidate (ADR-0041).

### Web app (build-time, Vite)

| Variable | Effect |
|---|---|
| `VITE_ASR_ENGINE=ce` | The consumer app uses the CE recognizer instead of the browser's |
| `VITE_CE_BRIDGE_URL` | Bridge address; default `ws://127.0.0.1:8091` |
| `VITE_SIGNALING_URL` | Signaling server for calls |

* **The Engine Lab.** It lives at `#/engine`, takes the bridge address in
  its own field and needs none of these variables.

## Health and readiness

| Check | How | Healthy means |
|---|---|---|
| Bridge up | the bridge prints `listening on …` | the socket is bound |
| Engine Lab | Connect in `#/engine` | "Connected · 1 recognizer"; Phase 1 shows the runtime healthy and running |
| API | `system.health` (project `local`) | `ready: true`, with this project's session counts only |
| API identity | `system.info` | `version 1`; `auth.local: true`; `api_keys: false` (keys stay off until A-5) |
| A recognition | Lab Start, then Stop | a final in "Final utterances"; Phase 7 "Epoch 1 ended" when the pipeline is on |
| Memory | Lab Phase 11 status | "stopped, kept" after Stop with memory on; "verified empty" after Erase |

* **What the API reports.** Health is project-scoped. It never reports
  engine-wide counts to a project (CE-P14-R010).

## Runbooks

| Symptom | Likely cause | Action |
|---|---|---|
| The bridge exits with "set CE_SHERPA_MODEL_DIR" | the model is not fetched | Run `adapters/ce-asr-sherpa/scripts/fetch-model.sh`, or use `cargo run --example scripted_bridge` for a test without the model |
| The Lab cannot connect (the WebSocket handshake is refused with 403) | the page's origin is not allowed | Add `--allow-origin http://HOST:PORT`, or open the page on an allowed port |
| `Address already in use` | another bridge is still running | Stop it (Ctrl-C in its terminal) or choose another `--listen` port |
| The final arrives ~0.3 s later than expected right after Start | capture start-up (observation O-1) | Expected; nothing is lost |
| No final after Stop | no audio reached the bridge (microphone permission, wrong device) | Check the Lab's Phase 2 format and Phase 13 permission panel; the API stream shows whether `utterance` events arrived |
| The Lab says memory is "kept" after Stop | memory on keeps the session for REWIND (D-15) | Erase memory, withdraw consent, start again, or disconnect. Each one erases |
| An API call answers `unauthenticated` | the client is not on the same computer (not a loopback peer), and API keys are off (A-5) | Connect from the same computer |
| The API connection is refused with 403 | a foreign origin | Check `--allow-origin` |
| The build fails with "No space left on device" | Cargo build caches | Delete `communication-engine/target/debug` and the bridge's `target/debug/incremental`, then rebuild |

* **Erasing all engine data.** Stop the bridge. All engine state is in
  memory, and nothing is written to disk unless `--log-finals` was given.
  In that case delete that file yourself.

## Rollback

* **Nothing to migrate.** There are no persistent stores or schema
  migrations, and no deployed service. A rollback is running an earlier
  commit.
* **`main` history.** `main` moves only by fast-forward (D-13), so every
  earlier state is a commit on its first-parent history:

| `main` at | What it contains |
|---|---|
| C2, this candidate (`README.md`) | Phases 1–15 and the fixes after C1 |
| `2cea3f6` (C1 `5261ffb` and its identity record) | Phases 1–15 |
| `a3d2ce7` | Phases 1–14 (Phase 14 public API) |
| `038f75d` | Phases 1–13 and the Phases 1–10 connection work |

* **To roll back locally**:

```bash
git checkout <commit>
```

  Then rebuild the bridge (`cargo build --release`, or `--example
  scripted_bridge`) and the web app (`npm ci && npm run build`).

* **What a rollback changes.**
  * A web app older than `a3d2ce7` has no Phase 14 panel.
  * A bridge older than `a3d2ce7` does not serve `/api/v1`; the SDK then
    reports `transport.connect_failed`.
* **Rewriting history.** `main` is never reset or force-pushed. A rollback
  of `main` itself would be a revert commit, made only with the owner's
  approval.

## Release notes

See `release-notes.md`.
