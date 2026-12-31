# Phase 15 evidence package — release candidate C2

This folder is the evidence that the Phase 15 specification asks for. It
is about one pinned candidate (ADR-0041).

* **Status.** Evidence complete for the approved scope, with a
  recommendation in `decision.md`.
* **Not certified.** Certification needs an independent reviewer and the
  owner (D-12). Nothing here is regulatory or third-party certification.
  Nothing has been released or deployed (A-7).

| Document | Requirement | What it holds |
|---|---|---|
| `traceability.md` | CE-P15-R002 | every P10–P15 requirement, with status and evidence |
| `../phases/phase-15-report.md` | CE-P15-R003 | the gates rerun at the candidate and the cross-phase browser test |
| `performance.md` | CE-P15-R004 | method and measured values; no thresholds |
| `reliability.md` | CE-P15-R005 | fault matrix and soak statement |
| `security-privacy.md` | CE-P15-R006 | threat model, findings, dependency review |
| `compatibility.md` | CE-P15-R007 | runtime vs compile-only vs untested, per target |
| `operations.md`, `release-notes.md` | CE-P15-R008 | configuration, health, runbooks, rollback; what changed |
| `risks.md` | — | risk ledger with dispositions |
| `decision.md` | CE-P15-R009 | go/no-go recommendation; reviewer and owner fields blank |
| `testing-guide.md` | — | how the owner tests it end to end |

## Candidate

* **C2 is the current candidate:** commit `417dcde`. It is C1 with the
  fixes listed in §C2 below. The documents in this folder were written at
  C1. Where C2 changed a result, they say so; the reruns at C2 are in
  §Reruns at C2.
* **C1** is commit `5261ffb`. It adds this folder, together with the
  Phase 15 code: `--print-config`, `scripts/candidate-identity.sh` and the
  browser and performance tests.
* **The next commit records C1's identity.** It runs
  `scripts/candidate-identity.sh` on a clean checkout of C1. That commit
  changes documentation only (this folder and the phase ledger), so it
  does not alter what was measured (ADR-0041 §Candidate and freeze).

### C1 identity

Output of `scripts/candidate-identity.sh` on a clean checkout of C1:

| Item | Value |
|---|---|
| Commit | `5261ffbc06a071e7cdba591d23889bc4ec988f19` |
| Working tree | clean |
| Rust (workspace) | rustc 1.97.0 (2d8144b78 2026-07-07) / cargo 1.97.0 (c980f4866 2026-06-30) |
| Pinned toolchain | `communication-engine/rust-toolchain.toml` channel 1.97.0 |
| MSRV (workspace / bridge) | 1.85 / 1.89 |
| Node / npm | v22.23.5 / 10.9.9 |
| SHA-256 `communication-engine/Cargo.lock` | `65caa357c460882ef0d0ebc1ccccfc3811d95bceaba3e8205f67ebea9ab8d1d7` |
| SHA-256 `communication-engine/adapters/talktual-bridge/Cargo.lock` | `581ae721b02af71996e34f5c8c48498f51d9ff938488423a4dc23ab8dc74fd8b` |
| SHA-256 `communication-engine/adapters/ce-asr-sherpa/Cargo.lock` | `47779ecadaa91c9c85632ac972ccd57e01c1ce7e8c25825bcc43384cdb7d875e` |
| SHA-256 `package-lock.json` | `c9c6cc69cd56af6b16910bf8baf7ef6a0a5530e7bb0eba93d3a69d6074154c27` |
| SHA-256 `signaling-server/package-lock.json` | `1ff49ebfab74210c58db51fe43da1e96a3a306e7dbf5fe8cf03457c943f0cf98` |
| SHA-256 `communication-engine/deny.toml` | `8a2284a6cf0bcd164ed4937913442af3faecfc2d7ddf569530c43e6fabefe22c` |
| SHA-256 `communication-engine/scripts/verify.sh` | `334dbc26a4e902c983730304d86ec696c5c0ecaa1e40beb1ced0d11e112c8946` |
| Build profiles | workspace `[profile.dev] debug = 1` (line 59 of Cargo.toml); release: Cargo defaults; RUSTFLAGS unset |
| Bridge configuration fingerprint | `a5a17a61f8f0e18dfee3a8d59fd3b7662a0e6a811646d42c636f4c78d0ce4786` (SHA-256 of `scripted_bridge --print-config`; the bridge binary prints the same settings with its default origins) |

* **The fingerprint, exactly.** It is the SHA-256 of the printed
  settings without the final newline:
  `printf '%s' "$(scripted_bridge --print-config)" | sha256sum`. The
  script's label says "SHA-256 of `scripted_bridge --print-config`", which
  leaves the newline out of the description. Piping straight into
  `sha256sum` gives `1908f5a3…2bbc` for the same settings. The label is to
  be corrected in the next candidate. Changing it now would change C1.
* **Checked after the commit.** The real bridge binary
  (`talktual-bridge --print-config`) prints byte-identical settings, so it
  has the same fingerprint.

### Reruns at C1 (clean tree, after the commit)

| Check | Result |
|---|---|
| `node e2e/ce-lab.mjs` | 11/11 passed |
| `node e2e/ce-api.mjs` | 4/4 passed |
| `node e2e/ce-perf.mjs` (release build) | completed; values in `performance.md` §Rerun at C1 |
| CI on C1 (`gates`, `msrv`) | run 52049392245: both success |

* **Before the commit.** The other gates in `../phases/phase-15-report.md`
  §3 (verify, MSRV, the bridge, the frontend) ran on the tree that became
  C1. No code changed between those runs and the commit.
* **Freeze.** Any later change to code, a lockfile, the toolchain or the
  configuration fingerprint makes a new candidate. Changes to Markdown in
  this folder or to the phase ledger do not.

## C2

### What changed since C1

* **Translation data.** The Spanish of `par-enes-dev-01/02/04` and
  `par-esen-dev-01/02/04` in `fixtures/translation/` had another meaning.
  It is corrected, the Phase 6 evaluation was rerun (held-out results
  unchanged), and the bridge no longer leaves the six out (R-7).
* **Lockfiles.**
  * `signaling-server/package-lock.json`: `ws` 8.21.0 → 8.23.4 (S-6);
  * `adapters/ce-asr-sherpa/Cargo.lock`: the engine's Phase 10–14 crates
    added, and `serde_json`, `serde` and `pin-project-lite` aligned with
    the workspace (`security-privacy.md` §Dependency review).
* **Tests and tooling.** `e2e/ce-bridge.mjs` clicks the Lab's "Connect"
  button by its exact name (Phases 13–14 added two buttons whose names
  contain "Connect"), and `candidate-identity.sh` labels the fingerprint
  "without its final newline", as C1's record promised.
* **Documentation.** The repository README describes Phases 1–15.

### C2 identity

Output of `scripts/candidate-identity.sh` on a clean checkout of C2:

| Item | Value |
|---|---|
| Commit | `417dcdef350aa124213988ddb8bf9884237ba40f` |
| Working tree | clean |
| Rust (workspace) | rustc 1.97.0 (2d8144b78 2026-07-07) / cargo 1.97.0 (c980f4866 2026-06-30) |
| Pinned toolchain | `communication-engine/rust-toolchain.toml` channel 1.97.0 |
| MSRV (workspace / bridge) | 1.85 / 1.89 |
| Node / npm | v22.23.5 / 10.9.9 |
| SHA-256 `communication-engine/Cargo.lock` | `65caa357c460882ef0d0ebc1ccccfc3811d95bceaba3e8205f67ebea9ab8d1d7` |
| SHA-256 `communication-engine/adapters/talktual-bridge/Cargo.lock` | `581ae721b02af71996e34f5c8c48498f51d9ff938488423a4dc23ab8dc74fd8b` |
| SHA-256 `communication-engine/adapters/ce-asr-sherpa/Cargo.lock` | `600546c81e1b882a265d0d947bd6ca9ce20542a71d9690beb9c60f008695c776` |
| SHA-256 `package-lock.json` | `c9c6cc69cd56af6b16910bf8baf7ef6a0a5530e7bb0eba93d3a69d6074154c27` |
| SHA-256 `signaling-server/package-lock.json` | `d85861c23ea1e1f06e8d14ff53179984f8a8e1ecb7688b3a175ff3c7461b55df` |
| SHA-256 `communication-engine/deny.toml` | `8a2284a6cf0bcd164ed4937913442af3faecfc2d7ddf569530c43e6fabefe22c` |
| SHA-256 `communication-engine/scripts/verify.sh` | `334dbc26a4e902c983730304d86ec696c5c0ecaa1e40beb1ced0d11e112c8946` |
| Build profiles | workspace `[profile.dev] debug = 1` (line 59 of Cargo.toml); release: Cargo defaults; RUSTFLAGS unset |
| Bridge configuration fingerprint | `a5a17a61f8f0e18dfee3a8d59fd3b7662a0e6a811646d42c636f4c78d0ce4786` (SHA-256 of `scripted_bridge --print-config` without its final newline; the bridge binary prints the same settings with its default origins) |

Against C1: the bridge configuration fingerprint, the workspace and
bridge lockfiles, the root `package-lock.json`, `deny.toml` and
`verify.sh` are unchanged. The `ce-asr-sherpa` and `signaling-server`
lockfiles changed, as listed above.

### Reruns at C2

Environment: the C1 table's machine, toolchain and browser (Chromium 158).
The real model is `sherpa-onnx-streaming-zipformer-en-2023-06-26`,
fetched with `adapters/ce-asr-sherpa/scripts/fetch-model.sh`, all
checksums ok.

| Check | Result |
|---|---|
| `scripts/verify.sh` | exit 0, "all gates passed": 2 195 passed, 0 failed, 14 ignored over 259 result lines, the same as C1 |
| MSRV (`cargo +1.85.0 check --workspace --all-targets --all-features`) | exit 0 |
| Bridge: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` | clean |
| Bridge: `cargo test` | 33 passed, 0 failed, 2 ignored |
| Bridge: `cargo test -- --ignored`, real model | 2/2 passed (`the_real_model_recognizes_a_fixture_streamed_like_talktual_does`, `the_real_model_and_semantics_find_the_time_in_a_fixture`) |
| Bridge: `cargo deny check` | advisories, bans, licences, sources ok; the four duplicate warnings of C1 |
| Adapter `ce-asr-sherpa`: fmt, clippy `-D warnings`, `cargo deny check` | clean; deny ok with the same four duplicate warnings |
| Adapter: `cargo test --locked --release -- --include-ignored`, real model | 3 passed (2 with the model) |
| Adapter: `evaluate_real all` (Phase 4 evaluation) | every WER, CER, reference and final hypothesis identical to `../phases/phase-4-real-asr.md` (51 rows) |
| Phase 6 evaluation, `test` and `dev` | `test` tables identical to `../phases/phase-6-evaluation.md`; memory exact on every dev item |
| Frontend: `npm run lint`, `npx vitest run`, `npm run build` | ok; 35 files, 597 tests passed; build ok |
| `npm run test:server` | 60/60 passed |
| `npm run test:e2e` (smoke, recovery, compat, conversation, intelligence, processing, a11y, ambient, validation, voice-wave, repro-loop) | exit 0; every suite passed |
| `node e2e/privacy-probe.mjs` | an idle connected call runs no recognizer |
| `node e2e/ce-lab.mjs` / `node e2e/ce-api.mjs` | 11/11 / 4/4 passed, on the clean commit |
| `node e2e/ce-bridge.mjs`, real model | 5/5 passed, on the clean commit: the call (speech → engine → translator → the other peer) and the Lab |
| `node e2e/ce-perf.mjs` | completed; `performance.md` §Rerun at C2 |
| `node e2e/voicemirror.mjs` | **not run**: it needs `espeak-ng`, a system package not installed here (it is not part of `npm run test:e2e`) |

* **What the real model heard.** The fixture says "good morning could you
  tell me where the train station is". Runs heard "TRAIN" or "DRAIN":
  Chromium loops the file as its microphone, so each capture starts at a
  different point. This is recognition accuracy, not a connection fault;
  `../phases/phase-4-real-asr.md` reports the model's accuracy.
* **Order.** verify, MSRV, the bridge and adapter gates, the evaluations,
  the frontend and the first `ce-bridge` run were on the tree that became
  C2; the `test:e2e` chain, `ce-lab`, `ce-api`, `ce-bridge`, `ce-perf` and
  the identity on the clean commit. No code changed in between.
* **CI** on C2 (`gates`, `msrv`): run 52060637909, both success.
