# Release notes — Communication Engine, Phases 10–15 (candidate C2)

These notes describe the candidate. They are not a release. A release
needs the owner's authorization (A-7) after the decision in `decision.md`.

## What is new

### Phase 10 — Multi-speaker and conversation (ADR-0036)

* Speakers, speaker segments, turns, overlaps, interruptions and
  backchannels are assembled from host-declared streams, user assertions
  or provider labels.
* Unknown stays unknown.
* Labels are session-local and never identity.
* No acoustic speaker modelling (A-1).
* Engine Lab: a "Who is speaking" field, "Speaking now", and lists of
  turns and segments.

### Phase 11 — Memory, REWIND and sync (ADR-0037)

* Opt-in session memory: `Retention` consent plus an explicit policy, and
  fail closed otherwise.
* It is bounded and in-memory only, with no audio.
* Timeline, transcript revisions, sync map and a REWIND cursor that
  replays "as it happened" or as final text.
* Verified erasure.
* Engine Lab: keep memory, load the timeline, open a cursor, step, erase,
  withdraw consent.
* The consumer Rewind page is unchanged (D-14).

### Phase 12 — Routing and resilience (ADR-0038)

* Capability descriptors and policy resolution in which privacy outranks
  preference.
* A deterministic router with reasons, circuits, bounded retries,
  budgets, and terminal cancellation and deadlines.
* No values are invented: the host supplies them (D-07).
* Engine Lab: route decisions and outcomes.

### Phase 13 — Modalities, devices, permissions, captions (ADR-0039)

* A modality envelope, device views with scoped ids and hot-plug, and a
  derived audio permission.
* Visual frame references and OCR contracts. They are a seam only: no OCR
  ships (A-4).
* Captions follow transcripts and speakers.
* A failing modality degrades alone.
* Engine Lab: captions, devices and permissions.

### Phase 14 — Public API, gateway and SDK (ADR-0040)

* API v1 at `/api/v1` on the bridge, with 19 operations over sessions,
  streams, usage, quota status, audit and credentials.
* The contract is strict, and idempotency keys apply only to safe
  operations.
* A project boundary on every resource.
* Resumable streams with credit.
* Usage reconciliation.
* Quotas come from configuration (none are set, A-6). API keys are off
  until a digest is approved (A-5).
* A TypeScript SDK in `src/sdk/`.
* Engine Lab: an API panel that follows the Lab's recognition.

### Phase 15 — Evidence (ADR-0041)

* **Candidate identity.**
  * `scripts/candidate-identity.sh`;
  * `--print-config` on the bridge and on the scripted bridge, whose
    output gives the configuration fingerprint.
* **Browser test of every Lab phase together.** `e2e/ce-lab.mjs`, 11 steps.
* **Performance probe.** `e2e/ce-perf.mjs`, values only.
* **Harness helpers.** `startWeb` and `startScriptedBridge`, which need no
  signaling server.
* **The evidence package.** `docs/release/`.

### Candidate C2 — fixes since C1

* **Translation data.** Three English–Spanish sentence pairs of the Phase 6
  fixtures had Spanish with another meaning. They are corrected, the
  Phase 6 evaluation was rerun, and the bridge's phrasebook now answers
  them (connection report finding 1, R-7).
* **Signaling server.** `ws` 8.23.4 instead of 8.21.0 in its lockfile, for
  a denial-of-service advisory (GHSA-37g9-w4hg-h9qr).
* **Real recognizer adapter.** Its lockfile now lists the engine's
  Phase 10–14 crates and the same `serde_json`, `serde` and
  `pin-project-lite` versions as the workspace: its `cargo deny` advisories
  and yanked crates are cleared.
* **Tests and tooling.** A selector fix in `e2e/ce-bridge.mjs`, and the
  fingerprint label in `candidate-identity.sh`.

## Compatibility

* **Existing interfaces.** The Engine Lab protocol and the engine's
  existing events are unchanged. Phases 10–14 added fields and messages
  behind new switches. Without them, behaviour is as before (Phase 12
  checked this byte for byte).
* **Toolchains.** Rust MSRV 1.85 for the workspace, and 1.89 declared for
  the bridge. Node 20+ for the web app.
* **Where it ran.** See `compatibility.md` for what ran (Linux x86_64,
  Chromium, scripted recognizer) and what was only compiled.

## Known limitations

* **The real speech model ran at C2 on synthetic speech only.** It was
  not tried with a human voice or a real microphone (`risks.md` R-1).
* **Scripted pieces.** Phases 6 and 9 run with scripted translation and
  speech in the Lab.
* **Phase 8 voice.** It has no engine call in the web app (D5).
* **Persistence.** None: everything ends with the process (A-2).
* **Not shipped.** No OCR (A-4), no API keys (A-5), no quota values (A-6).
* **Local API access.** Any local process can use the API as the local
  principal (`security-privacy.md` S-1).
* **Capture start-up.** Audio sent within ~300 ms of `ready` waits for
  capture start-up (O-1).
* **Owner items.** The connection report's open findings are listed in
  `risks.md`.

## Upgrade and rollback

* **No migrations.** Nothing needs migrating: there are no stores.
* **Rolling back.** See `operations.md` §Rollback.
