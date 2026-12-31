# Compatibility matrix (CE-P15-R007)

Each row states the kind of evidence (ADR-0041):

* **runtime** — executed here at the candidate;
* **runtime, scripted** — executed with CE's scripted recognizer, echo
  translator or tone synthesizer instead of a real model;
* **compile-only** — `cargo check`; nothing ran;
* **untested** — no evidence, so no claim.

## Rust toolchains and targets

| Target / toolchain | Evidence | Source |
|---|---|---|
| Rust 1.97.0 (pinned, `rust-toolchain.toml`), `x86_64-unknown-linux-gnu` | **runtime**: every workspace test, default and all features, plus the release gates | `verify.sh` here and in CI (`ubuntu-latest`) |
| Rust 1.85.0 (workspace MSRV), `x86_64-unknown-linux-gnu` | **compile-only**: `cargo +1.85.0 check --workspace --all-targets --all-features` | CI job `msrv`; local run |
| Bridge MSRV 1.89 (declared) | **untested** at 1.89. The bridge builds and tests with 1.97.0 | bridge `Cargo.toml` |
| `aarch64-apple-ios`, `aarch64-linux-android`, `x86_64-pc-windows-msvc`, `aarch64-apple-darwin` | **compile-only**: `cargo check` of every engine crate, including `ce-api`, all features | `verify.sh` cross-target step |
| `wasm32-unknown-unknown` | **compile-only**, for the crates without threads or audio I/O (`ce-core` … `ce-modality`; not `communication-engine` or `ce-api`) | `verify.sh` |
| macOS, Windows, iOS and Android at runtime | **untested** | — |

## Talktual bridge

| Configuration | Evidence |
|---|---|
| Linux x86_64, scripted recognizer (`scripted_bridge` example), debug and release builds | **runtime, scripted**: bridge `cargo test` (the scripted parts); `e2e/ce-lab.mjs`, `e2e/ce-api.mjs`, `e2e/ce-perf.mjs` |
| Linux x86_64, real sherpa-onnx streaming zipformer (INT8) | **untested at this candidate**: no model is present in this environment, and its 2 tests are `#[ignore]`d. The model path last ran in the Phase 8 human-test preparation (bridge README) |
| macOS and Windows with the real model | **untested** (sherpa-onnx ships native libraries; not run) |
| Bridge reached from another device (`--listen 0.0.0.0`) | **untested**; see `security-privacy.md` S-2 and S-3 |

## Web app and browsers

| Configuration | Evidence |
|---|---|
| Node 22.23.5, npm 10.9.9: lint, unit tests, production build | **runtime**: `npm run lint`, `npx vitest run`, `npm run build` |
| Chromium 158 (Playwright 1.63) with the fake microphone, Engine Lab at 1280 px and 390 px | **runtime, scripted**: `e2e/ce-lab.mjs`, `e2e/ce-api.mjs` |
| Firefox, Safari, mobile browsers | **untested** |
| Real microphone and loudspeaker in a browser | **untested** at this candidate; this is the owner's human test (`testing-guide.md`) |
| Consumer call flow (two windows through the signaling server) | **untested here**: the signaling server's packages are not installed in this environment, and installing them needs approval |

## API and protocol versions

| Interface | Version | Evidence |
|---|---|---|
| Public API | v1 (`/api/v1`), 19 operations (D-16) | **runtime** (gateway tests, bridge tests, SDK replay, browser) |
| Engine Lab protocol | v1 (the bridge `protocol.rs`), audio frames version 1 | **runtime, scripted** |
| TypeScript SDK | `src/sdk` against API v1 | **runtime** (vitest; browser through the Lab panel) |
| Engine configuration | `config_version` 1 | **runtime**; fingerprinted in `README.md` |

## Phases at runtime in the browser test

The test is `e2e/ce-lab.mjs`: one hands-free session, all switches on, at
the candidate.

| Phase | Shown working | Kind |
|---|---|---|
| 1 runtime, 2 capture | health, negotiated format | runtime, scripted (fake microphone) |
| 3 audio intelligence | analysis panel | runtime, scripted |
| 4 recognition | final "hello world again" from `ce.asr.scripted` | runtime, scripted |
| 5 meaning | observation linked to the final | runtime, scripted |
| 6 translation | `[es] HELLO WORLD AGAIN` from the echo translator | runtime, scripted |
| 7 pipeline | stages ran and ended together | runtime, scripted |
| 8 voice | **not offered** in the Lab (no engine call, D5) | untested |
| 9 speech output | test loudspeaker, tone synthesizer, played to the end | runtime, scripted |
| 10 conversation | turn attributed to "Alice" by user assertion | runtime, scripted |
| 11 memory, REWIND | consent, timeline, replay, verified erasure | runtime, scripted |
| 12 routing | decision `success · 1 attempt(s) · ce.asr.scripted` | runtime, scripted |
| 13 modalities | captions active and final | runtime, scripted |
| 14 API | the Lab recognition followed through the API; gap-free stream; usage reconciles | runtime, scripted |
