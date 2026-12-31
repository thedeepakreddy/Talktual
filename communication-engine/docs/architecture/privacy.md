# Privacy, data lifecycle and voice governance (foundations)

Phase 1 **represents** privacy decisions and enforces them in observable
output. It persists no user data of any kind and processes no media.

## Data classes

`DataClass` (ordered): `public` < `operational` < `personal` < `content` <
`biometric` < `secret`.

* **operational** — ids, states, counters, durations, capability names.
* **personal** — data about a person that is not communication content (e.g.
  language preference, account or device identifiers).
* **content** — transcripts, translations, messages.
* **biometric** — raw audio, voice prints, speaker embeddings.
* **secret** — credentials. Never visible under any policy.

## Where classification is enforced

| Surface | Rule |
| --- | --- |
| Logs/metrics (`ObservabilitySink`) | the runtime redacts every field above `RuntimeConfig.redaction.max_visible` (default `operational`) before the sink sees it; module observations pass through the same redaction |
| `CeError` `Display`/`Debug` | context above `operational` is redacted; sources never rendered |
| `RuntimeError` events | carry `ErrorReport`, redacted with the runtime policy |
| Event envelopes | every envelope declares `privacy`; runtime events are `operational`; module events declare their own class; the runtime never logs module attributes |
| Session config | language metadata is never logged; no free-form metadata field exists |
| Configuration | secret-looking keys must use `SecretRef` references; literals are rejected at `build()` and `start()` |

Tests: `tests/observability.rs` drives a module that logs, emits and fails
with a transcript and a token, and asserts neither reaches logs or error
reports (and that a permissive policy still hides secrets).

## Retention and consent representations

* `RetentionPolicy`: `ephemeral` (default), `session`, `bounded{max_ms}`.
  There is deliberately no "forever".
* `ConsentPurpose`: `capture`, `remote_processing`, `retention`,
  `voice_profile`. `ConsentState`: `unknown` (= not granted), `granted{at}`,
  `denied`, `revoked{at}`.
* Sessions record consent per purpose; capabilities declare
  `PrivacyFlags { processes, requires_consent, retention, leaves_device }`
  where `None` means unknown, never "safe".
* `DataErasure` is the deletion interface any future component that retains
  personal, content or biometric data must implement.

**Phase 11 enforces a retention gate** (ADR-0037): session memory records
only with the session's `retention` consent granted, a non-`ephemeral`
session retention and an explicit memory policy whose retention does not
outlast the session's. It never records `biometric` or `secret` events or
audio, and keeps everything in the engine process. Withdrawing `retention`
consent stops recording and erases the memory at once; `session` retention
erases it when the session closes; `bounded` retention expires records.
The engine implements `DataErasure` for session scope with a verified
report; subject-scope erasure is refused because memory does not link
records to subjects.

**Phase 2 enforces a capture gate** (ADR-0013): audio capture requires the
session's `capture` consent (optionally not older than
`audio.consent_max_age_ms`) **and** platform permission. It is checked
before any device opens, at every start, and continuously; revocation stops
data flow synchronously and releases the device. Generic gating of other
capabilities on `requires_consent` remains future work (no other capability
processes data yet).

### Audio data (Phase 2)

* Captured samples are **biometric** data. CE keeps them only in bounded
  in-memory rings and queues, hands them to the host, and never logs,
  persists, uploads or puts them in events.
* Device names are **personal** data (they can name people): returned in the
  catalog to the host, never in events or logs; events use opaque device ids.
* On revocation, queued blocks are purged, not delivered.

## Audio analysis (Phase 3)

Analysis describes the signal, never the person (ADR-0017): no identity,
emotion, health, personality or other trait inference; a closed set of six
signal conditions; overlap detection not claimed. Analysis events are
`Operational` and contain no samples. Analysis is local and ephemeral and
runs only on authorized capture streams under `Capture` consent; revocation
ends it and discards queued audio.

## Speech and language (Phase 4)

Transcript events are classified `Content` and language observations
`Personal` on the event envelope (`SpeechEvent::data_class`); everything
else is `Operational` (ADR-0022). Raw audio and transcript text are never
logged: runtime observations carry stream ids, adapter ids, configuration
fingerprints and end reasons only. Nothing is persisted or uploaded.
Language observations describe the language of the text, never the
speaker — no nationality, ethnicity, identity, location, emotion or health
inference. Recognition runs only on authorized capture streams; revocation
cancels the open utterance and discards queued audio.

## Semantic interpretation (Phase 5)

* **Classes.** Semantic observations carry mentions and normalized
  values, so they are `Content`. Lifecycle, context, rejection and
  degradation events carry ids, sizes and reasons only, so they are
  `Operational` (`SemanticEvent::data_class`).
* **Context** is ephemeral by default:
  * session scope per stream, bounded by items, bytes, TTL and utterance
    distance;
  * cleared at reset, stop, cancellation, session close and shutdown;
  * never persisted, never shared between streams or sessions.

  Only committed, `medium`-or-better entity observations enter it.
* **Locality.** Remote and local-service adapters are refused unless
  `policy.allow_remote` / `allow_local_service` is set by the host. The
  locality is disclosed in status, provenance and logs. The only adapter
  shipped runs in process.
* **Logs, health and metrics** never contain transcript or observation
  text (tested).
* **No inference about people.** Categories describe what was said
  (numbers, times, amounts, terms), never the speaker. There is no name,
  identity, emotion, health, nationality or location inference, and no
  autonomous action is taken on an observation. A `user_confirmed_fact`
  exists only after the host reports the user's confirmation.

## Translation (Phase 6)

* **Classes.** Translation results carry text, so they are `Content`;
  withdrawal, unavailable, rejection, degradation and lifecycle events
  carry ids, reasons and counts only (`TranslationEvent::data_class`;
  tested in the runtime tests).
* **Local-first.** Shipped adapters run in process. An adapter that
  declares `remote` locality is refused at start unless
  `privacy.allow_remote` is set, and is never used as an implicit
  fallback. No transcript or semantic context leaves the device by
  default.
* **No storage.** Results, hints and terminology live only in the worker
  for the stream's lifetime; nothing is persisted or logged.
* **No inference about people, no action.** Translation does not infer
  identity, gender, intent or emotion, and a translated request is not
  executed.

## Voice governance

Phase 1 set these prerequisites for any voice-profile capability: explicit, per-purpose
consent (`voice_profile`) from the voice's owner; authorization and access
control; revocation that triggers `DataErasure`; provenance for generated
audio; abuse prevention; and review. Nothing in Phase 1 certifies compliance
with any regulation.

**Phase 8 status.** Phase 8.4 (accepted) added `ce-voice::lifecycle`:
explicit enrollment and in-memory voice profiles, against these
prerequisites:
* per-purpose consent: the session's `voice_profile` consent is required
  at every boundary, plus an operation-scoped grant bound to subject,
  session and a purpose token;
* authorization and access control: default deny, ids are not permission;
* revocation that triggers erasure: revoking a profile's anchor grant
  runs the erasure workflow, and `DataErasure` is implemented.
  **Withdrawing session consent erases** (plan §11; audit A-1, owner
  decision B). Access is denied at once. The session's grants are then
  revoked and the profiles they anchor erased, at the next lifecycle
  call or `sweep` (`voice.md` VR-08);
* a bounded, operational-only audit trail.

Phase 8.7 added same-subject comparison against a stored profile. It
requires both `compare` and `extract_representation`, because crafted
probes can reconstruct the stored vector.

Still not implemented: cloning, conversion, TTS, identification,
verification, persistence and runtime integration. Profiles are process
memory only.

The analysis, representation and comparator **library calls** enforce no
grant. Only the lifecycle does. See [voice.md](voice.md) for the
architecture, threat model and residual risks.

## Orchestration (Phase 7)

* Orchestration events, status and logs are `Operational`. They carry
  stream and session ids, stage kinds, generations, epochs, utterance and
  revision numbers, frame positions, counts and durations. They never
  carry transcript, translation or observation text, or audio.
* The observer keeps bounded, in-memory, per-pipeline state: at most
  `observer_utterances` entries of (revision number, status, end time,
  end frame), plus latency reservoirs of 512 numbers each. It is dropped
  when the pipeline ends; nothing is persisted or transmitted.
* Stale outputs of earlier worker generations are dropped without being
  published. Only their identifiers are logged.

