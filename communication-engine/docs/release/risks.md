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
| R-1 | The real speech model behaves differently from the scripted recognizer: latency, errors, memory | high | likely | every recognition | Model path tested in Phases 4–8 (bridge README); its 2 tests stay ignored here; owner human test (`testing-guide.md` Part B) | owner | open: rerun with the model before any release |
| R-2 | A local process reads transcripts through the API as the local principal (S-1) | medium | unlikely on a single-user computer | API | loopback-only principal; origin check | owner (A-5 or a local token) | accepted for owner testing |
| R-3 | The bridge exposed beyond loopback has no authentication (S-2, S-3) | high if exposed | unlikely with defaults | Lab protocol, API | default `127.0.0.1`; documented | owner | open for any phone or remote use |
| R-4 | Memory is lost on restart; users may expect persistence | low | possible | Phase 11 | stated in the Lab and docs; in-memory by design (D-03) | owner (A-2) | accepted |
| R-5 | Unapproved values (quotas, thresholds, routing numbers) become defaults | medium | possible | P12, P14 | no library or bridge defaults; values come only from the host or the person testing (D-07, D-11, U-2) | executor | mitigated |
| R-6 | Long-running memory growth or leaks not observed | medium | unknown | bridge process | bounded stores with tests; 6 600 API requests and 120 Lab sessions on one process without error; no multi-hour soak | owner | open: soak before a release |
| R-7 | Three English–Spanish pairs in the Phase 6 translation test data are wrong (connection report finding 1) | low | certain | Phase 6 evaluation data | not changed (test data correction needs the owner's go-ahead) | owner | open: decision 5 in `decision.md` |
| R-8 | A pipeline restart keeps the conversation (connection report finding 2) | low | certain | Phases 7 and 10 | the current behaviour is tested (`the_conversation_follows_a_restarted_pipeline`); whether it is right is a product choice | owner | open |
| R-9 | Audio within ~300 ms of `ready` waits for capture start-up (O-1) | low | likely when audio arrives in bursts | bridge | nothing lost; measured in `performance.md`; cause not traced | executor | open: trace before tuning |
| R-10 | Confirming an unknown semantic observation gets no reply (connection report finding 3) | low | possible | Phase 5 Lab | not changed in Phases 10–15 | owner | open |
| R-11 | Certification is read as external or regulatory | high | possible | the whole package | every document says "not certified", and the decision is a recommendation (ADR-0041) | executor | mitigated |
| R-12 | The bridge and its tests are not in CI | medium | certain | bridge | the bridge `cargo test`, clippy and fmt run locally and are recorded per phase | owner | open: add a CI job (it needs the sherpa archive or a scripted-only feature) |
| R-13 | `npm audit` not run (S-6) | low | — | web dependencies | the lockfile digest is recorded | owner (O-4) | open |
| R-14 | Paced `stop` → `final` takes either ~1 ms or ~12 ms (O-2) | low | likely | bridge or engine | measured in `performance.md`; at most ~12 ms; cause not traced | executor | open: trace before tuning |
