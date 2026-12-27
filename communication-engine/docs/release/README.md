# Phase 15 evidence package — release candidate C1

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
