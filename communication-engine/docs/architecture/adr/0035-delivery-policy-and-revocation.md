# ADR-0035 — Delivery policy: Phase 8 gate, consent, revocation, corrections

Status: Accepted (Phase 9) · Date: 2026-12-17

## Context

Speech in a person's voice is the highest-risk output CE could produce.
Phase 8 policy is default deny and does not serve `create`. Phase 9 must
honour authorization, consent and revocation at intake and at playback
boundaries. It must also never play superseded, cancelled or stale work,
or play a correction twice.

## Decision

* **Voices that reference no profile.** `preset` and `parametric` results
  with `profile: None` carry no personal voice data. They need a valid
  `CreationResult` (Phase 8 `validate`, transient artifacts only) and
  nothing else.
* **Voices that reference a profile.** These are `profile_based`, or any
  voice with `profile: Some`. They need all of the following, checked in
  order; the first failure denies:
  * a Phase 8 `RequestContext` whose session is the output's session;
  * the session's `voice_profile` consent;
  * a `VoiceUseAuthorizer::authorize_voice_use` decision that counts a use.
* **Authorizer.**
  * The engine has none by default, so a request is denied with
    `delivery.policy_denied`.
  * `VoiceLifecycle` implements the trait with the real Phase 8
    `authorize`: scope `create`, profile must be active.
  * Phase 8 does not serve `create`, so this denies as `restricted`.
    Phase 9 does **not** widen Phase 8 policy.
* **Rechecks.**
  * The output driver calls `recheck_voice_use` (no use counted) for every
    live profile-referencing delivery every 250 ms; a denial revokes it.
  * Consent is enforced on change: `update_consent` withdrawing
    `voice_profile` or `remote_processing` revokes at once (it does not
    wait for the periodic recheck).
* **Revocation semantics:**
  * Queued affected deliveries end `Revoked` and are never played.
  * The playing one stops at the next write. At most the residual
    (≤ `lead_ms`) already handed to the device plays out; it is reported
    as `residual_ms`.
  * Unaffected deliveries continue.
  * Withdrawing `remote_processing` revokes every delivery of an output
    whose synthesizer is remote, and new ones are rejected.
  * Re-granting consent never resumes revoked work.
* **Remote synthesizers** need `allow_remote` and the session's
  `remote_processing` consent, the same rule as translation.
* **Corrections.**
  * `utterance {key, revision}` is monotonic per output: a revision at or
    below the latest accepted one is `delivery.stale`.
  * A higher revision atomically supersedes the key's live deliveries.
  * A completed predecessor is corrected according to
    `completed_correction` (`play` | `drop`).
  * Synthesis jobs carry generations, so late chunks of superseded or
    cancelled jobs are dropped.
* **No retention.** Written audio is dropped, and `replay` is unsupported.
  Request text never appears in events, errors, observations or status.

## Consequences

* Personalized speech is unavailable until a later phase serves `create`
  with its own review. The gate is tested with a test authorizer in the
  engine, and separately with the real lifecycle in `ce-voice`, which
  denies as `restricted`.
* The revocation latency at the device is bounded by `lead_ms`, not zero.
  This is documented and measured.

## Amendment (Phase 9 audit, 2026-12-26; see `PHASE9_AUDIT.md`)

* **Revocation order (F9-3).** The driver applies a batch's revocations
  after the batch's new requests. A request authorized just before a
  withdrawal can reach the driver together with the revocation, and it is
  then revoked, not played. A request whose acceptance timed out is
  cancelled for the same reason.
