# Phase 8.4 report: policy, grants, enrollment, profiles and erasure

Branch `claude/youthful-cannon-l2se16` (local only). Baseline `12456ab`.
This builds on 8.3 (`407219b`).

**Status:** implemented and verified locally. It awaits independent
review, and no later phase has started.

The evidence is synthetic, in memory and in-process. It is not
biometric accuracy, a security certification or legal-compliance
evidence. Real-speech behaviour is not validated.

## 1. Scope

| In scope (done) | Not done (excluded) |
|---|---|
| Default-deny policy at every lifecycle boundary | identification, search, verification, biometric authentication |
| Grant issue, validation, use counting, expiry, revocation | live profile matching, automatic enrollment |
| Explicit enrollment with isolated candidates and a commit-boundary recheck | voice cloning, generation, conversion |
| Profile create, read by id, values read, bounded subject-scoped listing, suspend, reactivate, versioned update, delete | Talktual or runtime wiring, the 8.7 job service |
| Bounded in-memory reference stores behind narrow interfaces | persistent or cloud storage, any database |
| CE-managed erasure with verification and honest outcomes | external calls, downloads, new dependencies |
| Bounded, privacy-safe audit ring | phases 8.5–8.7 |
| Race, adversarial, capacity, failure and privacy tests | |

## 2. Architecture

```text
            host (authenticates people, runs consent UX, attests consent)
              │ issue/revoke grants · end_session · erase_subject_data · sweep
              ▼
  ┌───────────────────────── VoiceLifecycle (ce-voice::lifecycle) ───────────────┐
  │ policy::evaluate (pure, default deny) ◀── ConsentSource (host: Phase 1 state)│
  │                                                                              │
  │ commit lock ─┬─ GrantStore    trait · InMemoryGrantStore   (bounded)         │
  │              ├─ ProfileStore  trait · InMemoryProfileStore (bounded, CAS)    │
  │              ├─ enrollment candidates (isolated, bounded, dropped on end)    │
  │              ├─ pending updates (cancel tokens) · blocked ids · tombstones   │
  │              └─ AuditLog (bounded ring of VoiceAuditRecord)                  │
  │ analysis lock ── AnalysisPipeline (8.2/8.3; never under the commit lock)     │
  └──────────────────────────────────────────────────────────────────────────────┘
  contracts: ce-core::voice::{policy, enrollment, erasure, audit, event, profile}
```

| Boundary | Where | Responsibility |
|---|---|---|
| Contracts | `ce-core::voice::{policy, erasure, audit, enrollment, event}` | `PurposeRef`, `RequestContext`, `VoiceGrant::validate`, new `DenyReason`s, `VoiceErasureTarget` / `ErasureCause` / `ErasureState` / `VoiceErasureReport`, `EnrollmentOutcome`, new `EnrollmentFailure`s, `VoiceAuditRecord`, new `VoiceEvent`s, `VoiceErasureId`, error codes |
| Policy | `lifecycle/policy.rs` | `evaluate`, `ConsentSource`, `SERVED_SCOPES` |
| Stores | `lifecycle/store.rs` | `GrantStore`, `ProfileStore`, `ProfileRecord`, in-memory reference stores |
| Grants | `lifecycle/mod.rs` | issue, status, revoke (cascade), authorization helper |
| Enrollment | `lifecycle/enroll.rs` | begin, add sample, finish, cancel, status; sample judging |
| Profiles | `lifecycle/profiles.rs` | read, values, list, suspend, reactivate, update, delete, sweep |
| Erasure | `lifecycle/erasure.rs` | workflow, `erase`, `end_session`, `erase_subject_data`, Phase 1 `DataErasure` |
| Audit | `lifecycle/audit.rs` | bounded ring |

There is no new crate. The lifecycle lives in `ce-voice` next to the
pipeline it reuses.

**Concurrency model.** One commit lock serializes every state change.
Each operation re-validates authorization, profile state and version
inside the lock immediately before writing. DSP analysis runs outside the
commit lock, under its own lock. Its result is committed only after that
recheck. So any revocation, erasure, consent change or competing update
that lands during an analysis is seen at commit. Admission never waits
behind an analysis.

## 3. Reconciliation with Phases 8.1–8.3

* **Decisions.** The architecture's names map onto the existing
  `PolicyDecision` / `DenyReason` (table in `policy.rs`). Three reasons
  were added: `purpose_mismatch`, `invalid_grant` and
  `policy_unavailable`. `ProfileStateMismatch` maps to the existing
  `profile_not_active`.
* **Purpose.** The approved plan's "purpose note (operational)", which 8.1
  had omitted, is now `PurposeRef`:
  * a 1..=64 char `[a-z0-9._-]` token, required on every grant and every
    request, and compared exactly;
  * its format excludes free text, e-mail addresses and phone numbers.

  Phase 1 `ConsentPurpose` is **unchanged**: session `voice_profile`
  consent is still required at every boundary.
* **Scopes.** No scope was added or redefined. The lifecycle serves
  `enroll`, `read_profile`, `extract_representation`, `modify_profile` and
  `delete`, and denies the other seven as `restricted`. `revoke` (the
  scope) is not used: revoking a *grant* is a host call.
* **Grant record.** `schema_version` and `purpose` were added.
  `VoiceGrant::validate` rejects malformed records, and the policy treats
  them as `invalid_grant`.
* **Profile lifecycle.** The 8.1 `ProfileStatus` machine is used
  unchanged. Terminal statuses (`deleted`, `revoked`, `expired`) are not
  stored as shells: the record is removed and a bounded tombstone remains.
* **Enrollment.** The 8.1 machine is used unchanged. Four failure reasons
  were added (`not_authorized`, `invalid_representation`,
  `test_data_refused`, `store_failed`), together with the
  `EnrollmentOutcome` classes the architecture asks for.
* **8.2/8.3 reuse.** Samples go through `AnalysisPipeline`: validation,
  quality gates, eligibility, output validation, and the representation
  checks on declared adapter, kind and extraction fingerprint. Enrollment
  adds:
  * a check that each accepted sample's representations are compatible
    with the first accepted sample's (8.3 `compatibility`, including the
    extraction fingerprint);
  * refusal of scripted adapters.

  Updates use the 8.3 characterization `update` rules.
* **Events.** `VoiceEvent` gained `authorization`, `profile_read`,
  `profile_update_refused` and `erasure`. All are operational.
* **Phase 1 erasure contract.** `DataErasure` is implemented: `Session`
  ends the session and `Subject` erases the subject's data. It reports
  `verified` only on a completed workflow. Phase 1 makes this a
  prerequisite for any component holding biometric data.

## 4. Policy and grant semantics

* **Default deny.** `evaluate` allows only a served scope with every check
  passing. The order is:
  1. served scope;
  2. readable inputs, else `policy_unavailable`;
  3. the grant exists;
  4. the grant is well formed;
  5. subject, session and purpose match;
  6. not revoked (revocation wins over expiry), not expired, and, at
     admission, not exhausted;
  7. scope granted;
  8. session consent granted;
  9. profile state.
* **Time** comes from CE's clock, never from the caller. A grant is valid
  strictly before `expires_at`.
* **Uses** are counted when an operation is admitted. Continuations (later
  samples, finish) and commit rechecks do not count again, so an admitted
  enrollment can finish on a single-use grant. If recording the use fails,
  the policy fails closed.
* **Fail closed.** A failing consent source, an unreadable grant store or
  an unrecordable use count all deny with `policy_unavailable`.
* **Revocation** (`revoke_grant`, host-level, idempotent):
  1. marks the grant revoked, so new operations are denied at once;
  2. cancels its pending enrollments (state `revoked`) and pending
     updates;
  3. runs the erasure workflow on every profile **anchored** to the grant.

  The 8.1 contract says `revoked` means data erased, and the Phase 1
  governance prerequisite is "revocation that triggers DataErasure".
  Revocation and erasure are still distinct operations with distinct
  outcomes:
  * erasure never revokes a grant;
  * revoking a grant that anchors nothing erases nothing.
* **Anchor.** A profile is anchored to its enrolling grant. Reactivation
  moves the anchor to the reactivating grant. The anchor's expiry or
  exhaustion suspends an active profile: its data is kept but it cannot
  be used.
* **What a grant implies.** Analysis permission implies no enrollment,
  retention, read, update or deletion (scopes are independent, and this is
  tested).
* **Stored about consent:** only an opaque `granted_by` reference, the
  purpose token, the scopes and the times. No consent wording, identity
  document or contact detail fits the formats.
* **Host responsibility.** CE cannot establish who stands behind a
  subject reference or that consent was lawfully obtained. Authentication,
  consent UX and identity verification are the host's. CE enforces and
  audits.

## 5. Enrollment and profile lifecycle

```text
Enrollment: begin ─▶ AwaitingInput ─add_sample─▶ Validating ─(analysis, unlocked)─▶ AwaitingInput
            AwaitingInput ─finish─▶ Validating ─▶ Processing ─commit (recheck)─▶ Completed
            any non-terminal ─▶ Cancelled | Revoked | Expired (input TTL) | Failed{reason}

Profile:    Active ⇄ Suspended (suspend, or anchor expired/exhausted ↔ reactivate)
            Active | Suspended ─erasure─▶ removed (tombstone: Deleted | Revoked | Expired)
```

* **Explicit only.** Nothing runs on its own. Enrollment allows one open
  enrollment per subject, and a repeated `finish` returns the same outcome
  (no duplicate profile).
* **Candidates** hold the accepted samples' characterizations and
  representation values. Nothing can read them, and they are dropped on
  every terminal state. The profile takes the best sample (most usable
  speech) without averaging. No source audio is kept: the pipeline borrows
  the clip.
* **Refused as test data:** synthetic input sources and scripted
  analyzers or representers, even with valid values (`test_data_refused`).
* **Commit:** recheck authorization, check capacity (global and per
  subject), validate the profile, then insert. A store failure fails the
  enrollment with `store_failed`. A half-written record is removed, or
  blocked if removal fails.
* **Access** is by explicit id under a grant for the same subject. Unknown,
  erased, blocked and other subjects' ids all give
  `voice.profile_unavailable` with the same message; the audit records the
  precise reason.
* **Enumeration** lists only the grant's own subject, bounded by
  `max_list`. There is no search.
* **Every change is compare-and-swap on the version.** A stale version gets
  `version_conflict`, and a missing record is never written back.
* **Updates are candidate-based:**
  1. admit, and register as pending work;
  2. analyse;
  3. judge, against the current representations;
  4. merge the characterization (8.3 rules);
  5. recheck policy, state and version;
  6. compare-and-swap.

  On failure the previous version is untouched.
* **No history:** the record is replaced, so no old biometric versions
  accumulate.
* **Integrity:** every read checks the profile contract, the
  non-cryptographic fingerprint and that values match their summaries. A
  failing record is **blocked**, never returned, and remains erasable.
* **Retention:** `temporary` profiles are erased when their TTL ends (on
  access or by `sweep`). `session` profiles are erased by `end_session`.
  `persistent` is refused.

## 6. Erasure semantics

```text
Requested ─▶ Authorized ─▶ DeletionPending ─▶ Deleting ─▶ VerificationPending ─▶ Completed
   └─────────────┴──────────────┴──────────────┴──────────────┴──▶ Incomplete | Failed
```

* **Targets.**
  * `profile` and `subject`: callers with the `delete` scope, own subject
    only.
  * `session`: host, `end_session`.
  * `grant`: host, revocation.
  * Host-level subject erasure: `erase_subject_data` or `DataErasure`.
* **DeletionPending** blocks the resolved ids, so no read, update or
  reactivation can use them. It also cancels and discards matching
  candidates, and cancels pending updates on the target and on any
  resolved profile.
* **Deleting** removes each record (metadata, characterization and values
  together), with `store_retries` extra attempts. Session erasure also
  removes the session's grants.
* **VerificationPending** reads every id back and re-scans the store for
  anything else the target covers.
* **Outcomes:**
  * `completed` only when nothing is retrievable;
  * `incomplete` when something was deleted and something remains blocked;
  * `failed` when nothing could be deleted.

  A repeated request retries. Repeating a completed erasure reports
  `already_erased` (bounded tombstones), and concurrent repeats delete
  exactly once.
* **Not claimed:** destruction of host copies, backups, swap, storage
  remanence or anything outside CE-managed memory.

## 7. Storage limitations

* The reference stores are **process memory only**, not durable and not
  production storage. Everything is lost when the process ends.
* The `GrantStore` and `ProfileStore` traits are the persistence seam.
  They choose no database, encryption, key management or backup design.
* Store calls are serialized by the lifecycle's commit lock. Contract:
  * all-or-nothing calls with honest errors;
  * compare-and-swap `replace`;
  * `insert` refuses duplicates and a full store.

## 8. Audit and privacy

* `VoiceAuditRecord` holds:
  * schema version, sequence number and time;
  * correlation id and subsystem;
  * one operational `VoiceEvent`: ids, scope, decision, state, counts and
    bounded codes.
* It never holds audio, values, characteristics, subject references,
  purposes, consent references or credentials. Tests serialize every
  record of a full scenario and check for those.
* The ring is bounded (`audit_capacity`), and drops are counted. **No
  durability or tamper-evidence is claimed.**
* `Debug` output of the lifecycle, the records and the stores is redacted
  (counts and ids only).

## 9. Threat model

| Threat | Mitigation | Evidence (test) |
|---|---|---|
| Unauthorized creation | default deny, `enroll` scope, session consent | `every_lifecycle_operation_is_denied_without_a_valid_grant`, `analysis_permission_implies_nothing_else` |
| Cross-subject access | subject binding; uniform `profile_unavailable` | `access_is_by_explicit_id_for_the_same_subject_only` |
| Wrong purpose, scope or session | exact binding | `the_policy_denies_by_default_and_names_every_reason` |
| Revoked or expired grant | checks at admission and commit; revocation cancels work | `revocation_during_analysis_cancels_it_and_nothing_is_committed`, `authorization_is_rechecked_at_the_commit_boundary`, `revocation_during_an_update_aborts_it_and_erases_the_anchored_profile` |
| Enumeration or id guessing | ids are not authorization; subject-scoped bounded listing; UUID ids | `enumeration_is_subject_scoped_and_bounded` |
| Scripted or synthetic data treated as real | implementation-kind and source checks | `scripted_and_synthetic_data_never_become_a_real_enrollment` |
| Malformed data | contract validation; bounded refusal | `malformed_or_incompatible_representations_are_rejected`, contract tests |
| Update race / lost update | compare-and-swap versions | `concurrent_updates_never_lose_an_update_silently` |
| Deletion bypass or resurrection | block, cancel, compare-and-swap, tombstones | `erasure_during_an_update_cancels_it_and_prevents_resurrection`, `erasure_during_an_enrollment_leaves_no_profile` |
| Audit leakage | operational events only; redaction | `audit_records_are_operational_and_carry_no_voice_or_personal_data` |
| Resource exhaustion | every collection bounded | `saturation_never_over_commits_and_cleans_up_everything`, `audit_tombstones_and_finished_statuses_are_bounded`, `pending_updates_are_bounded`, capacity tests |
| Policy unavailable | fail closed | `consent_withdrawal_and_policy_outage_fail_closed_everywhere` |
| Partial deletion or store failure | honest `incomplete`/`failed`, blocked, retry | `store_failures_give_honest_incomplete_outcomes_and_stay_blocked` |
| Silent store corruption | integrity check, block | `corrupted_records_are_blocked_never_returned` |

**Boundary:** CE does not authenticate the person behind a subject
reference or establish legal consent. A host that lies about consent
defeats these controls; the audit trail records what it attested.

## 10. Test matrix (Phase 8.4)

| Suite | Tests | Covers |
|---|---|---|
| `ce-core/tests/voice_lifecycle_contracts.rs` | 6 | purpose and context serde; grant validation; the full erasure transition matrix; report consistency; outcome classes; audit records and new events |
| `ce-voice/tests/lifecycle_policy.rs` | 8 | every deny reason; default deny for unserved scopes; issue needs consent; every operation denied without a grant; scope independence; revocation (idempotent, immediate, beats expiry); use limits; consent withdrawal and outages; grant capacity and sweep |
| `ce-voice/tests/lifecycle_enrollment.rs` | 10 | valid enrollment; silence, noise, empty, clipped and insufficient input; synthetic and scripted refusal; malformed and incompatible representations; cancellation and deadlines; revocation during analysis; commit-boundary recheck (expiry, consent); store-failure commit; duplicates, capacity and expiry; best sample without averaging |
| `ce-voice/tests/lifecycle_profiles.rs` | 9 | id-only access; cross-subject denial; values scope; bounded enumeration; suspend and reactivate with invalid transitions and versions; anchor expiry and reactivation; versioned atomic updates with rollback on store failure; concurrent updates (6 threads, one winner); corruption blocked; retention; capacity |
| `ce-voice/tests/lifecycle_erasure.rs` | 11 | delete, verify, idempotent repeat; suspended profiles and subject erasure with candidates; session end; transient, persistent and partial store failure and verification failure; races with update, enrollment and revocation; concurrent repeated erasure (8 threads); reads racing deletion; revocation ≠ erasure; Phase 1 `DataErasure` |
| `ce-voice/tests/lifecycle_privacy_resources.rs` | 5 | audit redaction over a full scenario; redacted `Debug`; bounded audit, tombstones and finished statuses; bounded pending updates; saturation (10 concurrent enrollments for 6 slots, with cancellations); limit validation |

**49 new tests.** Races are forced, not left to timing: a test gate holds
the real DSP analyzer mid-analysis. The analysis itself is the real one.

## 11. Verification evidence

See `phase-8-progress.md`, "Phase 8.4 evidence", for the commands and
results.

## 12. Measurements (release build, synthetic, in memory, one process)

From `cargo run --release -p ce-voice --example lifecycle_bench`:

| Operation | µs / op |
|---|---|
| issue grant | 0.6 |
| enroll (begin + 2 s sample + finish) | ≈ 7 500 (dominated by DSP analysis) |
| read profile metadata | 12 |
| read representation values | 12 |
| list subject profiles (21 held) | 268 |
| update from a 2 s sample | ≈ 7 400 |
| suspend or reactivate | 22 |
| erase a subject holding 1 / 16 / 64 profiles | 11 / 34 / 124 |
| revoke a grant anchoring 1 / 16 / 64 profiles | 10 / 42 / 191 |

* **Per profile:** about 2.9 KB of serialized metadata (characterization
  and summaries), plus 128 B of representation values (32 × f32).
* **Default bounds:**
  * 64 profiles;
  * 256 grants;
  * 8 open enrollments × 8 samples;
  * 8 pending updates;
  * 1024 audit records;
  * 256 tombstones;
  * 64 finished statuses.

Timings come from one machine and are indicative only. Listing scans the
store (O(n), n ≤ `max_profiles`).

## 13. Known limitations

* **Hosts.** Host attestation is trusted (section 9).
* **Storage.** It is in memory only and not durable (D3). Persistence,
  encryption, backups, retention policy and production security need
  separate approval.
* **Concurrency.**
  * Analyses are serialized by one lock. Bounded parallelism is the 8.7
    job service's.
  * Revocation cancels an in-flight analysis through its token. A single
    frame of work may still finish, and its result is then discarded.
* **Blocked profiles** wait for a repeated erasure request: `sweep` does
  not retry them. Integrity-failed records stay blocked until erased.
* **Anchor and sessions.** `end_session` removes that session's grants. A
  profile of another session anchored to one of them becomes suspended,
  not erased (its own session or a delete erases it).
* **Tombstones and audit.** Tombstones keep the subject reference (no
  voice data) and are bounded; the oldest are dropped. After that, a
  repeat erasure of a very old id reports `profile_unavailable` instead of
  `already_erased`.
* **Sample rate.** The 8.3 limitation remains: sample rate is not part of
  compatibility. Source conditions travel with each value, and no
  invariance is claimed.
* **Evidence.** All of it is synthetic. Nothing here is evidence of
  biometric accuracy, security certification or compliance.

## 14. Deviations from the plan and architecture

* **`ce-testkit` is not used.** Its `communication-engine` dependency
  would make a heavy dev-dependency for `ce-voice`. The lifecycle tests
  have their own small harness (`ce-voice/tests/common`).
* **`ProfileRequirement::HoldsData` and friends** exist in `evaluate` for
  completeness and tests. The lifecycle checks profile state after loading
  the record, so the precise denial is audited without revealing whether
  an id exists.
* **Scope combinations.** Profile updates require both `enroll` and
  `modify_profile`. Representation reads require both `read_profile` and
  `extract_representation`. This is stricter than one scope each; the 8.1
  docs say values need `extract_representation`.
* **Host-level `erase_subject_data`** was added to implement the Phase 1
  `DataErasure` contract. It only deletes and returns no data.

## 15. Decisions for review

1. **Grant revocation erases anchored profiles.** This follows the 8.1
   contract, plan §11 and Phase 1 governance. The 8.4 architecture's
   "revocation and erasure are distinct" is met as separate operations and
   outcomes. If revocation should only suspend, that is a one-line policy
   change in `revoke_grant`, and it needs a decision.
2. **Purpose as an opaque token** (plan: "purpose note"). A closed,
   CE-defined purpose taxonomy would need a product and legal decision.
3. **Enrollment takes the best sample without averaging.** Aggregating
   across samples is a modelling decision.
4. **One open enrollment per subject**, and a per-subject profile limit
   (default 4).
5. **Sample-rate compatibility** (open since 8.3).
6. **Whether `sweep` should retry blocked erasures automatically.**
