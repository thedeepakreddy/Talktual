# Security and privacy review (CE-P15-R006)

* **Reviewer.** The executor. This is not an independent review: the
  independent reviewer named in `decision.md` should repeat it.
* **Scope.**
  * the engine workspace;
  * the Talktual bridge: the Engine Lab protocol on `/` and the public API
    on `/api/v1`;
  * the TypeScript SDK and the Engine Lab page;
  * the dependency set at the candidate.
* **Out of scope.** The consumer call flow and the signaling server, which
  did not change in Phases 10–15.

## Assets and data classes

| Asset | Class (ADR privacy rules) | Where it lives |
|---|---|---|
| Microphone audio | content | bridge memory while a recognition runs; never retained (D-04) |
| Transcripts, translations, captions | content | engine events; engine memory only with consent and policy (D-05) |
| Speaker labels typed by a person | personal | session-local; never identity (CE-P10-R011) |
| Memory journal | content / personal by record | process memory, bounded, erasable; never on disk (D-03) |
| Voice measurements (Phase 8) | biometric | never reaches the API: `data_allowed` drops biometric and secret classes on every stream |
| API credentials | secret | **none exist**: keys stay off until a digest is approved (A-5) |
| Finals log (`--log-finals`) | content | a file on disk, **opt-in**, off by default; its path is kept out of the configuration fingerprint |

## Entry points and controls

| Entry point | Controls at the candidate | Evidence |
|---|---|---|
| WebSocket `/` (Engine Lab) | `Origin` allowlist (localhost and 127.0.0.1 on 5173, 4173 and 8080, plus `--allow-origin`); listens on `127.0.0.1:8091` by default | bridge tests; README |
| WebSocket `/api/v1` | same origin check; only a **loopback peer** is the local principal (`peer.ip().is_loopback()`); other paths under `/api` answer 404; foreign origins 403 | `other_api_paths_and_foreign_origins_are_refused` |
| API requests | strict versioned contract; unknown ops and fields refused; frame size limit; deadlines; project boundary on every resource | `the_contract_is_versioned_and_strict`, `other_projects_resources_do_not_exist` |
| API streams | personal and content data only with `include_content`, which needs the `content:read` scope; biometric and secret never | `ce-api` `stream.rs` `data_allowed`; `streams_are_ordered_credited_resumable_and_end_once` (redaction) |
| Audit | principal, operation and outcome; no bodies or secrets | `health_is_project_safe_and_host_sessions_are_read_only` |
| Browser storage | the Lab and SDK keep nothing in `localStorage`, `sessionStorage` or IndexedDB (searched at the candidate) | — |
| Outbound network | the engine and bridge depend on no HTTP client and make no outbound calls | `Cargo.toml` of every crate (no HTTP client dependency) |

## Findings

| ID | Finding | Severity | Status |
|---|---|---|---|
| S-1 | Any process on the same machine can connect to `/api/v1` without an `Origin` header and becomes the local principal with every scope, including `content:read`. On a shared, multi-user computer, another local user could read Lab transcripts while they run | medium (loopback only) | Accepted for owner testing on a single-user computer (D-18). Closing it needs API keys (A-5) or a local token; owner decision, `risks.md` R-2 |
| S-2 | The Engine Lab protocol has no authentication. If the bridge is started with `--listen 0.0.0.0`, a client on the network that sends no `Origin` can run recognitions | medium if exposed; none on the default loopback | Existing since Phase 1. Keep the default loopback address. Phone use (README) needs this solved first; `risks.md` R-3 |
| S-3 | No TLS: `ws://` on loopback | low on loopback | A phone or remote use needs `wss://` and HTTPS; untested |
| S-4 | `--log-finals` writes transcript text to a file in clear | low (opt-in, documented) | Unchanged; off by default |
| S-5 | Memory integrity uses `fnv1a64`, which detects accidental corruption but not tampering (`cryptographic: false`) | low (in-memory, single process) | D-06; cryptographic integrity waits for A-5 |
| S-6 | Web dependency advisories. `npm audit` ran at C2 (it sends the public list of package names and versions to the npm registry, nothing else; it first ran by itself during `npm ci`). Signaling server: `ws` 8.21.0, high, GHSA-37g9-w4hg-h9qr (memory exhaustion through pong responses). Web app, test and build tools only: `jsdom` 26.1.0 → `parse5`, high, GHSA-wp8c-jm64-5g84; `semver` 6.3.1 under Babel, moderate, GHSA-rfgr-cjwv-66j6 | high for `ws` (it is served); low for the rest (never shipped, trusted input) | `ws` fixed at C2 (8.23.4, lockfile only; `npm audit --omit=dev` in `signaling-server`: 0). The other three stay: the `jsdom` fix is a major version (owner's call, R-13) |

No finding is a regression introduced by Phases 10–15 beyond S-1, which
Phase 14 introduced by design (D-18) and documented in ADR-0040.

## Dependency review

* **`cargo deny`.** It runs in `verify.sh` at the candidate over the
  workspace and checks advisories, licences, bans and sources (result in
  `../phases/phase-15-report.md` §3). It was also run over the bridge's own
  lockfile with the bridge's `deny.toml`: advisories, bans, licences and
  sources ok, with four duplicate-version warnings (`bzip2`, `getrandom`,
  `syn`, `windows-sys`), which that configuration reports without failing.
* **Phase 15 adds no dependency.** It adds no crate, no npm package, no
  model, no dataset, no native library and no cryptographic library.
* **Lockfile digests.** They are recorded in `README.md` §Candidate. A
  changed lockfile makes a new candidate.
* **At C2.** Two lockfiles changed, adding no package:
  * `signaling-server/package-lock.json`: `ws` 8.23.4 (S-6);
  * `adapters/ce-asr-sherpa/Cargo.lock`: the engine's own Phase 10–14
    crates were missing (a clean build added them). Its `serde_json`
    1.0.154 had three advisories, and `serde`, `serde_derive`,
    `serde_core` 1.0.229 and `pin-project-lite` 0.2.18 were yanked. They
    now match the workspace (1.0.157, 1.0.230, 0.2.19), and `cargo deny
    check` with the adapter's own `deny.toml` passes, with the same four
    duplicate warnings as the bridge.

## Privacy restrictions re-checked

These are unchanged and still enforced by the tests named in the phase
reports:

* **Biometric data.** No biometric speaker modelling (A-1). Biometric data
  is never on API streams.
* **Audio.** No audio retention (D-04).
* **Memory.** Memory needs `Retention` consent and an explicit policy, and
  fails closed otherwise (D-05). Withdrawing consent erases memory at once.
* **The consumer Rewind page.** It keeps its "Nothing is kept" promise
  (D-14, owner).
* **Speaker labels.** They are never presented as identity.
