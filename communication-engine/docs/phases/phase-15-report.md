# Phase 15 report: Evidence package and release candidate (not certified)

* **Status:** evidence assembled for the approved scope, with a
  recommendation in `../release/decision.md`.
  * **Not certified.** Certification needs an independent reviewer and the
    owner (D-12).
  * Nothing here is regulatory or third-party certification.
  * Nothing was released or deployed (A-7).
* **Basis:**
  * the plan, `PHASES_10_15_PLAN.md` (§4, CE-P15-R001..R009; decisions
    D-12, D-13; owner items A-6, A-7);
  * the decision record, ADR-0041;
  * the evidence package, `../release/`.
* **Base:** `main` at `a3d2ce7` (Phase 14).
* **Dependencies:** none added. No crate, npm package, model, dataset,
  provider, native or cryptographic library.
* **Not a feature phase.** No engine behaviour changed: the workspace
  crates are untouched. The code added is the tooling the evidence needs:
  candidate identity and the browser and performance tests.

## 1. What was built

* **Candidate identity (CE-P15-R001).**
  * The bridge (`talktual-bridge`) and the `scripted_bridge` example take
    `--print-config`. It prints the effective engine, bridge and API
    settings (`config_text()`) and exits, without opening a socket, a
    model or the microphone. The output names no file path, so its SHA-256
    is a stable configuration fingerprint.
  * `engine_config()` is now a public function. `Bridge::new` uses it, so
    the printed engine settings are the ones the bridge runs with.
  * `scripts/candidate-identity.sh` prints the identity table: commit, a
    clean or dirty tree, toolchains, MSRVs, Node and npm, the SHA-256 of
    every lockfile, `deny.toml` and `verify.sh`, build profiles,
    `RUSTFLAGS`, and the configuration fingerprint.
* **Cross-phase browser test (CE-P15-R003).** `e2e/ce-lab.mjs` drives the
  Engine Lab with every phase switched on, in one Chromium page against
  the production build. It uses the real bridge and engine, with the
  scripted recognizer and a fake microphone. Its 11 steps:
  1. connect the Lab and the API, and switch every phase on;
  2. one hands-free recognition, followed live through the API;
  3. Phases 1–4: runtime health, format, capture, transcript;
  4. Phase 5 meaning and Phase 6 translation;
  5. Phase 7 pipeline: stages, then "Epoch 1 ended";
  6. Phase 10: a turn under the asserted name;
  7. Phase 12 routing and Phase 13 captions;
  8. Phase 11 memory: timeline, REWIND cursor and replay of the transcript;
  9. Phase 9: the test loudspeaker plays to the end;
  10. erase ("verified empty"); Disconnect ends the API stream with
      "session closed", with a gap-free sequence; usage reconciles;
  11. 390 px with no sideways overflow, and no page errors.
* **Performance probe (CE-P15-R004).** `e2e/ce-perf.mjs` measures, against
  the release build of the scripted bridge, over three runs:
  * the API `system.health` round trip;
  * Lab socket open → `ready`;
  * `stop` → `final` with paced audio;
  * `stop` → `final` with a burst at `ready`.

  It reports values only; there are no thresholds (A-6).
* **Harness.** `e2e/harness.mjs` gained `startWeb` (build, then preview)
  and `startScriptedBridge`. Neither needs the signaling server.
  `e2e/ce-api.mjs` now uses them; its assertions are unchanged.
* **Evidence package (CE-P15-R002, R004–R009).** `../release/`:
  * traceability;
  * performance;
  * reliability (the fault matrix);
  * security and privacy;
  * compatibility;
  * operations;
  * release notes;
  * risks;
  * the decision record;
  * the owner's testing guide;
  * ADR-0041 (candidate, freeze, evidence levels).

## 2. Requirements

| ID | Status | Evidence |
|---|---|---|
| CE-P15-R001 | closed | §1; `README.md` §Candidate (recorded by the documentation-only commit after C1); bridge test `the_config_text_is_stable_and_names_no_path` |
| CE-P15-R002 | closed | `traceability.md`: 64 requirements, 46 closed, 16 closed within a stated limit, 2 open (P13-R002 behind A-4, P14-R004 behind A-5) |
| CE-P15-R003 | closed, limited | §3; the recognizer, translator and synthesizer are scripted; Phase 8 has no engine call in the web app (D5) |
| CE-P15-R004 | closed (values only) | `performance.md` |
| CE-P15-R005 | closed, limited | `reliability.md`; no multi-hour soak (R-6) |
| CE-P15-R006 | closed, limited | `security-privacy.md`; `cargo deny` on the workspace and the bridge; `npm audit` not run (O-4) |
| CE-P15-R007 | closed | `compatibility.md` |
| CE-P15-R008 | closed | `operations.md`, `release-notes.md` |
| CE-P15-R009 | closed (recommendation only) | `decision.md`; reviewer and owner fields blank |

## 3. Verification

These checks ran on the tree that became candidate C1. No code changed
between the checks and the commit; only Markdown files were written in
between, and no gate reads them.

| Check | Result |
|---|---|
| `scripts/verify.sh` (full gate) | exit 0, "all gates passed": 2 195 passed / 0 failed / 14 ignored over 259 result lines, identical test for test to the Phase 14 run. That is expected, since no workspace crate changed. It covers fmt, clippy `-D warnings`, docs, every per-phase release gate, the cross-target compile checks and `cargo deny` (advisories, bans, licences, sources ok) |
| MSRV `cargo +1.85.0 check --workspace --all-targets --all-features` | exit 0 |
| Bridge: `cargo fmt --check`, `cargo clippy --all-targets -D warnings`, `cargo test` | clean; 33 passed / 0 failed / 2 ignored (the real-model tests; the model is not on this machine). The one new test is the configuration text |
| Bridge: `cargo deny check` (bridge lockfile, bridge `deny.toml`) | exit 0: advisories, bans, licences, sources ok; 4 duplicate-version warnings |
| Frontend: `npm run lint`, `npx vitest run`, `npm run build` | clean; 35 files, 597 tests passed; build ok (the existing chunk-size warning) |
| Browser, `node e2e/ce-lab.mjs` (Chromium 158, fake microphone, production build, scripted recognizer) | 11/11 passed |
| Browser, `node e2e/ce-api.mjs` (same set-up) | 4/4 passed |
| `node e2e/ce-perf.mjs` (release build) | completed; values in `performance.md` |
| CI (`gates`, `msrv`) on C1 | run 52049392245: both success |

**At the clean candidate.** C1 is `5261ffb`. After the commit, on the
clean tree:

* `scripts/candidate-identity.sh` ran. Its table is in
  `../release/README.md` §Candidate. The configuration fingerprint is
  `a5a17a61…4786`, the same as before the commit.
* `e2e/ce-lab.mjs` passed 11/11 and `e2e/ce-api.mjs` passed 4/4.
* `e2e/ce-perf.mjs` reran. Blocks A, B and D agree with the first run. In
  one run of C the median moved to 12.2 ms. A scratch copy of the probe
  then showed that paced `stop` → `final` takes one of two values, about
  1 ms or about 12 ms (O-2, `risks.md` R-14). The cause is not traced.

**Found and fixed during the work.**

* **The performance probe sent `{type:"end"}`.** That message does not
  exist; the Lab protocol's message is `stop`. The probe timed out until
  this was corrected.
* **Constant ~300 ms from `stop` to `final`.** The first version of the
  probe sent its audio as one burst right after `ready`. It found that
  `stop` → `final` was about 300 ms whatever the audio length.
  * A temporary drain log, since removed, showed what happens. Audio sent
    in the first ~300 ms after `ready` waits for capture start-up; the
    bridge drains it and every sample is consumed. Nothing is lost.
  * The probe now measures paced audio and the burst separately.
  * The start-up window is recorded as observation O-1 (`performance.md`,
    `risks.md` R-9). Its cause is not traced, and no behaviour was changed.
* **The Phase 14 report said 253 result lines.** Its own log shows 259, the
  same as this run; the totals 2 195 / 0 / 14 were right. Corrected in
  `phase-14-report.md`.
* **The fingerprint definition was imprecise.** After the commit, a
  hand-check piped `--print-config` straight into `sha256sum` and got a
  different value. The script hashes the output without its final
  newline. The documents now give the exact command (ADR-0041,
  `../release/README.md`). The script's label is left for the next
  candidate, so C1 is not changed.
* **Draft corrections.**
  * Drafts of `operations.md` and `risks.md` said the bridge passes routing
    values of its own. It passes none (U-2). Corrected.
  * A draft of the traceability summary miscounted Phase 15 rows. The
    counts are now checked by script.

## 4. Changes

| Area | Files |
|---|---|
| Bridge | `src/lib.rs` (`engine_config()`, `config_text()`), `src/main.rs` and `examples/scripted_bridge.rs` (`--print-config`), `tests/api.rs` (one test). No dependency or lockfile change |
| Scripts | `communication-engine/scripts/candidate-identity.sh` (new) |
| Browser tests | `e2e/harness.mjs` (two helpers), `e2e/ce-api.mjs` (uses them), `e2e/ce-lab.mjs` and `e2e/ce-perf.mjs` (new); `.gitignore` ignores `e2e/.ce-lab/` screenshots |
| Docs | ADR-0041; `docs/release/` (11 files); this report; the plan's ledger row 15; the Phase 14 result-line count |

The engine workspace, the web app's source and the consumer pages are
unchanged.

## 5. Limitations and open items

* **The real speech model was not exercised at this candidate** (R-1). It
  is not on this machine, and downloading it needs the owner's go-ahead in
  this environment. The owner's human test (`testing-guide.md` Part B) is
  the first item for the decision record.
* **Scripted pieces.** The recognizer, translator and synthesizer are
  scripted in every browser run here. Phase 8 has no engine call in the web
  app (D5).
* **One platform at runtime.** Runtime evidence is Linux x86_64 and
  Chromium only. Four other targets are compile-only.
* **Not run.** No soak (R-6); no `npm audit` (O-4).
* **The bridge is not in CI** (R-12).
* **Environment blockers.** The signaling server's packages are not
  installed here. `e2e/ce-bridge.mjs`, the consumer call flow, is therefore
  not rerun; its last recorded runs are in the Phase 4 and 5 reports.
* **Owner decisions.** Listed in `decision.md`.

## 6. After this phase

* **Phases 10–15 are complete** for the approved scope. What remains is
  the owner's work:
  * acceptance testing (`testing-guide.md`);
  * the independent review;
  * the decisions in `decision.md`.
* **New candidates.** A change after C1 makes a new candidate (ADR-0041).
  To produce one:
  1. rerun the gates and the browser tests;
  2. run `scripts/candidate-identity.sh` on the new commit;
  3. update `../release/README.md` §Candidate.
* **C2 (2026-12-27).** The first new candidate, `417dcde`: the fixes after
  C1 (translation data, two lockfiles, a test selector), with every gate
  and browser test rerun and the real model exercised for the first time
  in Phases 10–15. Recorded in `../release/README.md` §Candidate.
