# Risk ledger at the candidate

**What each field means.**

* **Severity and likelihood** — the executor's assessment. The reviewer
  may change them.
* **Disposition:**
  * `mitigated` — controls exist and are tested;
  * `accepted for owner testing` — fine on one computer, not for a
    release;
  * `open` — needs an owner decision or an approval gate.
* **Waivers** — none is granted here. A waiver needs the owner, with an
  expiry.

| ID | Risk | Severity | Likelihood | Scope | Mitigation / evidence | Owner | Disposition |
|---|---|---|---|---|---|---|---|
| R-1 | The real speech model behaves differently from the scripted recognizer: latency, errors, memory | high | likely | every recognition | At C2 the model ran here on synthetic speech: the bridge's 2 and the adapter's 2 real-model tests passed, the Phase 4 evaluation matched its record on all 51 rows, and `e2e/ce-bridge.mjs` passed 5/5 (call and Lab, through Chromium's fake microphone). Not tried: a human voice, a real microphone (`testing-guide.md` Part B) | owner | open: the owner's human test before any release |
| R-2 | A local process reads transcripts through the API as the local principal (S-1) | medium | unlikely on a single-user computer | API | loopback-only principal; origin check | owner (A-5 or a local token) | accepted for owner testing |
| R-3 | The bridge exposed beyond loopback has no authentication (S-2, S-3) | high if exposed | unlikely with defaults | Lab protocol, API | default `127.0.0.1`; documented | owner | open for any phone or remote use of the bridge itself. The server deployment (`deploy/engine`, 2026-12-31) keeps the bridge on loopback behind `/engine`, which requires an allowed Origin, forwards only the engine protocol and caps connections per client |
| R-4 | Memory is lost on restart; users may expect persistence | low | possible | Phase 11 | stated in the Lab and docs; in-memory by design (D-03) | owner (A-2) | accepted |
| R-5 | Unapproved values (quotas, thresholds, routing numbers) become defaults | medium | possible | P12, P14 | no library or bridge defaults; values come only from the host or the person testing (D-07, D-11, U-2) | executor | mitigated |
| R-6 | Long-running memory growth or leaks not observed | medium | unknown | bridge process | bounded stores with tests; 6 600 API requests and 120 Lab sessions on one process without error; no multi-hour soak | owner | open: soak before a release |
| R-7 | Three English–Spanish pairs in the Phase 6 translation test data are wrong (connection report finding 1) | low | certain | Phase 6 evaluation data | corrected at C2 with the owner's go-ahead; Phase 6 evaluation rerun (held-out results unchanged, `../phases/phase-6-evaluation.md` §Correction); the bridge answers them | owner | closed at C2 |
| R-8 | A pipeline restart keeps the conversation (connection report finding 2) | low | certain | Phases 7 and 10 | the current behaviour is tested (`the_conversation_follows_a_restarted_pipeline`); whether it is right is a product choice | owner | open |
| R-9 | Audio within ~300 ms of `ready` waits for capture start-up (O-1) | low | likely when audio arrives in bursts | bridge | nothing lost; measured in `performance.md`; cause not traced | executor | open: trace before tuning |
| R-10 | Confirming an unknown semantic observation gets no reply (connection report finding 3) | low | possible | Phase 5 Lab | not changed in Phases 10–15 | owner | open |
| R-11 | Certification is read as external or regulatory | high | possible | the whole package | every document says "not certified", and the decision is a recommendation (ADR-0041) | executor | mitigated |
| R-12 | The bridge, the real recognizer adapter (`ce-asr-sherpa`) and their tests are not in CI | medium | certain | bridge, adapter | the bridge `cargo test`, clippy and fmt run locally and are recorded per phase. The adapter's stale lockfile and its `cargo deny` failures went unnoticed from Phase 10 until C2 for this reason; fixed at C2 | owner | mitigated: the `bridge` CI job (`.github/workflows/communication-engine.yml`, 2026-12-31) runs fmt, clippy and the bridge tests with the real adapter, then the browser test through the engine; closed after its first green run on GitHub |
| R-13 | Known advisories in the web dependencies (S-6) | low | — | web dependencies | `npm audit` ran at C2: the one shipped finding (`ws`, signaling server) is fixed; three remain in test and build tools only (`jsdom` → `parse5`, `semver` under Babel) | owner | mitigated; upgrading `jsdom` is a major version, owner's call |
| R-14 | Paced `stop` → `final` takes either ~1 ms or ~12 ms (O-2) | low | likely | bridge or engine | measured in `performance.md`; at most ~12 ms; cause not traced | executor | open: trace before tuning |
