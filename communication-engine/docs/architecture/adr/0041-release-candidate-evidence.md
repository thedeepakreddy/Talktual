# ADR-0041 — Release-candidate evidence and the go/no-go record

Status: Accepted (Phase 15) · Date: 2026-12-27

## Context

Phase 15 asks for certification evidence about "a pinned candidate commit,
configuration fingerprint, build provenance and target matrix — not a
moving branch". It also says:

* internal certification is not regulatory or third-party certification;
* benchmarks need a reproducible method and an approved source for any
  threshold;
* compatibility claims must say what kind of evidence backs them;
* a frozen candidate that changes needs its affected evidence rerun;
* nothing is released or deployed without the owner's authorization.

Before this phase the evidence was spread across ten phase reports and two
browser tests. Nothing named one commit, one toolchain and one
configuration. No test ran every Engine Lab phase together, and nothing
measured API overhead.

## Decision

### Candidate and freeze

* The candidate is one commit on `main`, called **C1** in the evidence
  package (`docs/release/`). Its identity comes from
  `scripts/candidate-identity.sh`:
  * the commit and whether the tree is clean;
  * the rustc, cargo, Node and npm versions;
  * the pinned toolchain and the MSRVs;
  * the SHA-256 of every lockfile, of `deny.toml` and of `verify.sh`;
  * the build profiles and `RUSTFLAGS`;
  * the bridge's **configuration fingerprint**.
* The fingerprint is the SHA-256 of the `--print-config` output without
  its final newline, which is how `scripts/candidate-identity.sh`
  computes it. To reproduce it by hand:
  `printf '%s' "$(scripted_bridge --print-config)" | sha256sum`.
  Piping the output straight into `sha256sum` hashes the newline too, and
  gives a different value. The bridge and the
  scripted example both print their effective settings in canonical form:
  the engine configuration as JSON, then the bridge settings and the API
  gateway settings.
  * The finals-log path is reduced to `set` / `off`, so no file path leaks
    into the record.
  * A changed setting changes the text. The bridge test
    `the_config_text_is_stable_and_names_no_path` checks both rules.
* The candidate is frozen after C1. Any change to code, lockfiles, the
  toolchain or configuration makes a new candidate, and its evidence is
  rerun.
  * Exception: changes limited to `docs/release/` and the phase ledger. They
    record evidence and do not alter what was measured.
  * The package states which commits are documentation-only.

### Evidence levels

Every claim in the package carries one of these labels:

| Level | Meaning |
|---|---|
| **runtime** | executed on this machine at the candidate (named OS, CPU, toolchain, browser) |
| **runtime, scripted** | executed, but with CE's scripted recognizer, echo translator or tone synthesizer in place of a real model |
| **compile-only** | `cargo check` for a target; nothing ran there |
| **untested** | no evidence; the claim is not made |

### Measurements

* Performance is measured, not judged. No target or threshold is approved
  (A-6), so the package gives values, their method and the spread between
  repeated runs, with no pass or fail.
* `e2e/ce-perf.mjs` measures, through the real bridge and engine:
  * API round trips;
  * Lab session bring-up;
  * recognition stop-to-final latency, with paced audio and with a burst.
* The earlier phases' benchmark programs are rerun at the candidate.

### Decision record

* `docs/release/decision.md` holds the executor's recommendation: scope,
  supported and excluded targets, evidence level, limitations and residual
  risk.
* Its reviewer and owner fields are left blank.
* The package never says "certified". Certification needs an independent
  reviewer and the owner (D-12). Release and deployment stay behind A-7.

## Consequences

* A reviewer can rerun every number:
  * `scripts/verify.sh`, `scripts/candidate-identity.sh`;
  * `node e2e/ce-lab.mjs`, `node e2e/ce-api.mjs`, `node e2e/ce-perf.mjs`;
  * the bridge `cargo test`.
* The bridge gains `--print-config` (both binaries) and two public
  functions, `engine_config()` and `config_text()`. There is no behaviour
  change: the bridge builds its engine from `engine_config()`, which holds
  the same values it used before.
* `e2e/harness.mjs` gains `startWeb` and `startScriptedBridge`, which run a
  production build and the scripted bridge without the signaling server.
  The existing `startStack` is unchanged.
* Not covered, and stated as such: a real model, real devices, other
  operating systems at runtime, soak beyond the measured runs, and
  third-party review.
