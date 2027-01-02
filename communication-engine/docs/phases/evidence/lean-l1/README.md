# Lean launch L1 — evidence

Step L1 of `docs/platform/13-lean-launch.md`: own translation (pivot,
number verifier), own voice with shaping, the ARM64 build, and the provider
adapters off by default. Decisions: ADR-0047 and ADR-0048.

All runs were made on 2027-01-02 (UTC) in an x86-64 Linux container with no
GPU. Timings come from that shared machine and say nothing about the target
server (L2 measures that). The ARM64 runs used qemu-user emulation and
carry no speed information.

| File | What it shows |
|---|---|
| `engine-verify.txt` | `scripts/verify.sh` for the engine workspace (cargo-deny skipped: not installed here; CI runs it) |
| `engine-msrv.txt` | the workspace checks with the declared MSRV, Rust 1.85 |
| `own-models-ci.txt` | the CI job for `ce-own-models`: fmt, clippy (warnings denied), tests with stub models, the real espeak-ng test |
| `bridge-ci.txt` | the CI job for the bridge: fmt, clippy, tests (recognizer, services, own route with stubs), the scripted bridge build |
| `web-lint.txt`, `web-vitest.txt` | the app: typecheck, all unit tests |
| `server-tests.txt` | the signalling server's tests |
| `web-e2e.txt` | every browser suite (`npm run test:e2e`), including `engine-own.mjs` (own route with stub models, no provider) |
| `own-real-e2e.txt` | the app in Chromium with the **real** models (Hungarian guest, English host), local only |
| `own-real-samples.txt` | real OPUS-MT translations: numbers, prices, times, protected-name tokens |
| `voice-vowel-clusters-ab.txt` | recognizer check of the voice with and without Piper's vowel clusters |
| `arm64.txt` | the ARM64 cross-build and its runs under emulation (translate, speak, prepare) |
| `fetch-prepare.txt` | the pinned model fetch (second run: nothing downloaded) and the voice prepare step |
