# Phase 8 handoff: voice intelligence

* **Audience:** whoever integrates, extends or audits Phase 8 next.
* **Scope (owner):** Phase 8 deliverables plus their integration
  boundaries and dependencies.
* **Code state:** the 8.9 A-1 fix `b4f0d7a` plus the re-check
  follow-up after it (C-1, C-2, C-13 and documentation). This is the
  last code change; the final SHA is in `phase-8-closure.md`. History:
  * the 8.8 implementation `08296d0`;
  * the review follow-up `4062ac8` (tests, documentation, and the
    `src/eval.rs` field renamed from `tampered` to `malformed`);
  * the A-1 fix `b4f0d7a` (`lifecycle/mod.rs`, `profiles.rs`, tests).

  Branch `claude/youthful-cannon-l2se16`. `main` is at `c273872`; later
  commits are local until the owner approves a push.
* **Companion documents:**
  * `docs/architecture/voice.md`: how it works;
  * `docs/architecture/voice-comparison.md`: the comparison contract;
  * `phase-8-evaluation.md`: synthetic results;
  * `phase-8-traceability.md`: requirements;
  * `phase-8-progress.md`: the ledger;
  * `phase-8-audit.md`: the independent audit;
  * `phase-8-closure.md`: the final disposition.

## 1. What Phase 8 delivers, in one table

| Delivered | Not delivered (and why) |
|---|---|
| Voice contracts in `ce-core::voice` (8.1) | runtime and facade integration, voice events, job service (**D5**, deferred, no slot) |
| Model-free DSP analysis `ce.voice.dsp`, the `ce.voice.stats` representation and the `ce.voice.cosine` comparator (8.2) | real-speech accuracy evidence (synthetic only) |
| Representation integrity (8.3) and compatibility (8.5) | identity embeddings, models, datasets (gated) |
| Comparison semantics (`UncalibratedMeasure`) (8.6) | calibration, thresholds, verification and identification |
| `VoiceLifecycle`: grants, consent, enrollment, in-memory profiles, erasure, audit, same-subject comparison (8.4, 8.7) | persistence (D3), profile-to-profile and cross-subject comparison, budgets, rate limits and rounding (owner exclusions) |
| Evaluation module, pinned gate and reports (8.8) | creation (**D6** scripted creator not built after the 8.6 re-scope) |

## 2. Architecture and module map

`ce-voice` depends on `ce-core` and `ce-audio-intel` only. The facade
crate `communication-engine` does **not** depend on it.

```text
host ──▶ ce_voice::VoiceLifecycle ── commit lock (Mutex<State>) ──▶ in-memory stores (grants, profiles, enrollments, audit)
   │            │  policy: ConsentSource (host) + VoiceGrant (scopes)          ▲
   │            └─ AnalysisPipeline ─▶ analyzer ce.voice.dsp ─▶ representer ce.voice.stats
   │                                                                    comparator ce.voice.cosine
   └──▶ direct library calls (pipeline / representer / comparator): NO grant check (VR-03)
```

| Module | Role | Phase |
|---|---|---|
| `ce-core/src/voice/{common,config,capability}.rs` | ids, codes, settings, limits, capabilities | 8.1 |
| `ce-core/src/voice/{analysis,characteristic}.rs` | analysis result, characteristic registry (sensitive namespaces prohibited) | 8.1, 8.3 |
| `ce-core/src/voice/{representation,similarity}.rs` | representation, compatibility, comparison outcome and semantics | 8.1, 8.5, 8.6 |
| `ce-core/src/voice/{policy,enrollment,profile,erasure,audit,event}.rs` | grants, scopes, decisions, lifecycle states, erasure, audit and event contracts | 8.1, 8.4 |
| `ce-core/src/voice/creation.rs` | creation and adaptation contracts only (no implementation) | 8.1 |
| `ce-voice/src/{analyzer,features,clip,quality}.rs` | DSP analysis, clip checks, input quality | 8.2 |
| `ce-voice/src/characterization.rs` | per-characteristic comparison and update (no score) | 8.3 |
| `ce-voice/src/representation.rs` | `ce.voice.stats`: 32 dims, ≥ 16 kHz, FNV fingerprints | 8.2; integrity 8.3; compatibility 8.5 |
| `ce-voice/src/similarity.rs` | `ce.voice.cosine`, `UncalibratedMeasure` | 8.2; semantics 8.6 |
| `ce-voice/src/pipeline.rs` | analysis pipeline: deadline, cancellation, output validation | 8.2 |
| `ce-voice/src/lifecycle/` | `mod.rs` (lifecycle, grants), `policy.rs`, `enroll.rs`, `profiles.rs` (profiles, comparison, refresh), `erasure.rs`, `audit.rs`, `store.rs` | 8.4, 8.7 |
| `ce-voice/src/{scripted,synth,eval}.rs` | labelled test adapters, synthetic signals, the evaluation | 8.2, 8.6, 8.8 |

## 3. Contracts, lifecycle, grants, scopes and consent

**Operations on `VoiceLifecycle`:**

| Group | Operations |
|---|---|
| Grants | `issue_grant`, `grant_status`, `revoke_grant` |
| Enrollment | `begin_enrollment`, `add_sample`, `finish_enrollment`, `cancel_enrollment`, `enrollment_status` |
| Profiles | `profile`, `profile_representations`, `list_profiles`, `suspend_profile`, `reactivate_profile`, `update_profile`, `delete_profile` |
| Comparison | `compare_with_profile` |
| Erasure and housekeeping | `erase`, `erase_subject_data`, `end_session`, `sweep` |
| Observation | `status`, `audit_records` |

**Every grant-scoped operation needs two consents.** Host-level calls
differ: `issue_grant` needs session consent only, while `revoke_grant`,
`grant_status`, `erase_subject_data`, `end_session`, `sweep`, `status`
and `audit_records` need neither. The two consents are:
1. the session's `voice_profile` consent from the host's
   `ConsentSource`;
2. a `VoiceGrant` bound to subject, session, purpose, scopes, expiry and
   an optional use limit.

The host attests; CE enforces.

**Scopes and policy:**
* **Served scopes:** `enroll`, `read_profile`, `extract_representation`,
  `modify_profile`, `delete`, `compare`. Every other scope is denied
  (`Restricted`).
* **Comparison** needs **both** `compare` and `extract_representation`,
  and the same subject (owner decision).
* **Denials** name their reason: `ScopeNotGranted`, `GrantRevoked`,
  `GrantExpired`, `SessionConsentMissing`, `SubjectMismatch`,
  `Restricted`, and others. Evaluation E-14 exercises them.

**Lifecycle:**
* **Enrollment** (`EnrollmentState`) runs `Created → AwaitingInput →
  Validating → Processing`, then ends in one of `Completed`, `Failed`,
  `Cancelled`, `Revoked` or `Expired`.
* **Profiles** (`ProfileStatus`) are `Active ⇄ Suspended`, then end in
  one of `Revoked`, `Expired` or `Deleted`. `Revoked` means the data is
  erased.
* **Revoking a grant** erases every profile it anchors, inside one
  critical section.
* **Withdrawing session consent** (`ConsentState::Revoked`) is denied at
  once. It then revokes all the session's grants, with the same effect,
  at the next lifecycle call or `sweep` (A-1, decision B).
* **Refresh** (suspension by a comparison) writes back only a record
  that passed full verification (F-1).

**Integrity:**
* FNV-1a 64 fingerprints over values and metadata;
* a mismatch blocks the profile;
* **not tamper-proof** (D7).

**Bounds:** see `voice.md` §3. All stores, lists, audit records,
tombstones and pending updates are bounded, and capacity refusals are
typed.

## 4. Commands

Run from `communication-engine/`:

| Purpose | Command | Kind |
|---|---|---|
| All gates | `scripts/verify.sh` | executed: fmt, clippy `-D warnings`, tests (default and all features), release gates for Phases 3–8, examples, cross targets, `cargo deny` |
| Format | `cargo fmt --all -- --check` | executed |
| Lint | `cargo clippy --workspace --all-targets --all-features -- -D warnings` | executed |
| Tests | `cargo test --workspace --all-targets` (and `--all-features`) | executed; 7 pre-existing Phase 7 audit reproductions are `#[ignore]` |
| Voice gates | `cargo test --release -p ce-voice` | executed, including the pinned evaluation |
| Evaluation report | `cargo run --release -p ce-voice --example evaluate_voice` | executed; the cost table is not pinned |
| MSRV | `cargo +1.85.0 test --workspace --all-targets` | executed |
| Supply chain | `cargo deny check` (inside `verify.sh`) | executed |
| Cross targets | `aarch64-apple-ios`, `aarch64-linux-android`, `x86_64-pc-windows-msvc`, `aarch64-apple-darwin`, `wasm32-unknown-unknown` (inside `verify.sh`) | **compile-only** |

**Operational note.** Give every checkout its own `CARGO_TARGET_DIR`.
Cargo hashes workspace crates by their path relative to the workspace,
so two checkouts sharing one target directory reuse each other's
artifacts. In 8.8 that produced stale test binaries with the other
checkout's paths baked in.

## 5. Evidence index

| Claim | Evidence | Where verified |
|---|---|---|
| F-1: no unverified write-back | `lifecycle/profiles.rs` `Verified`, `refresh`; `tests/lifecycle_compare.rs` `f1_*` (4) | `phase-8-7-review.md` §3 at `c273872`; re-run at `08296d0` |
| F-2: revocation and update are linearized with comparison | `tests/lifecycle_compare.rs` `f2_*`; `tests/common/mod.rs` `Gate` | same; limitation R-1 |
| 8.7 Stage E: accepted with limitations | `phase-8-7-review.md`; `evidence/phase-8-7/*.txt` | reviewer run at `c273872` |
| The evaluation is deterministic and pinned | `tests/evaluation.rs`, `tests/data/evaluation.snapshot.md` | `verify.sh` at `08296d0` (§7) and `4062ac8` (§9 of `phase-8-8-report.md`); reviewer re-run and mutations (`phase-8-8-review.md`) |
| Evaluation numbers | `phase-8-evaluation.md` | example run at `4062ac8` (`evidence/phase-8-8/evaluate_voice.out`) |
| Every voice type round-trips through JSON (exactly, or to a fixed point) | `tests/serde_roundtrip.rs` | `4062ac8` (list completed after review V-1) |
| Sensitive inference is prohibited | `ce-core/tests/voice_contracts.rs::characteristic_ids_are_namespaced_and_sensitive_inferences_are_prohibited` | every `verify.sh` |
| Audit records carry no voice or personal data | `tests/lifecycle_privacy_resources.rs::audit_records_are_operational_and_carry_no_voice_or_personal_data` | every `verify.sh` |
| Erasure is verified and idempotent | `tests/lifecycle_erasure.rs` (11) | every `verify.sh` |
| No new third-party dependency in Phase 8 | `git diff c5320eb^ 08296d0 -- Cargo.toml Cargo.lock 'crates/*/Cargo.toml'`: adds only the workspace crate `ce-voice`, which uses existing workspace dependencies. The lockfile patch bumps in `e4d3a5b` were owner-approved. `cargo deny` passes. | this session; `phase-8-audit.md` |
| CI green on the pushed baseline | Actions runs 49854587748 and 49854583917 (`gates`, `msrv`) at `c273872` | GitHub (not used as acceptance) |
| 8.8 independent review: ACCEPTED WITH LIMITATIONS | `phase-8-8-review.md`; `evidence/phase-8-8/review/` | reviewer run at `7f8f627` |
| 8.9 independent audit: NOT ACCEPTED on A-1 | `phase-8-audit.md`; `evidence/phase-8-9/audit/` | auditor run at `f8a1a48` |
| A-1 fixed: withdrawing consent erases (owner decision B) | `lifecycle/mod.rs` `authorize`, `lock`, `apply_withdrawals`, `revoke_locked`; `profiles.rs` `sweep`; `tests/lifecycle_consent_withdrawal.rs` (7 tests); `evidence/phase-8-9/a1-mutations.txt`, `verify-a1.txt`, `msrv-a1.txt` | `b4f0d7a`, plus the re-check follow-up |
| A-1 re-check: ACCEPTED WITH LIMITATIONS | `phase-8-9-recheck.md`; `evidence/phase-8-9/recheck/` | reviewer run at `b4f0d7a` |

## 6. Risk register

| ID | Issue | Impact | Mitigation | Residual risk | Owner decision | Status |
|---|---|---|---|---|---|---|
| VR-01 | crafted probes reconstruct a stored vector (32 queries) | comparison is extraction-equivalent | both scopes required, same subject | full | 8.7: accepted, no budgets | accepted |
| VR-02 | a host can use comparison as a 1:1 verification primitive | misuse as identity check | `UncalibratedMeasure`, no threshold, docs | host behaviour | 8.7: accepted | accepted |
| VR-03 | library calls enforce no grant | consent bypass by a host that calls them directly | documented in `pipeline.rs`, `voice.md` and `privacy.md` | until D5 | D5 slot | open |
| VR-04 | FNV is not tamper-proof | undetected deliberate tampering | detects corruption only; in-memory | adversarial memory access | D7: no crypto | accepted |
| VR-05 | no job service: no queue, deadlines or supervision; work runs on the host's thread | a host thread can be held for one analysis | per-call deadline and cancellation in the pipeline | no abandonment or pool | D5 slot | deferred |
| VR-06 | synthetic evidence only | real-world accuracy unknown | labelled everywhere | full | none | standing |
| A-1 / VR-08 | consent withdrawal did not erase (plan §11) | biometric data outlived withdrawal | **fixed:** a withdrawal revokes the session's grants and erases what they anchor, at the next lifecycle call or `sweep`; access is denied at once | until that next call or sweep, data is held but unreadable; edge cases C-3 and C-5 (`voice.md` VR-08) | **owner decision B** (implement) | **closed** |
| A-2 / VR-09 | last permitted use of a use-limited anchor grant is counted, then denied, and the profile suspended | a host loses one use and the profile is suspended | documented | — | optional fix (behaviour change) | recorded |
| A-8 | `list_profiles` skips records that fail integrity, without blocking or auditing them | an integrity failure is noticed later (at the next read or sweep) | no data leaks | — | optional fix | recorded |
| VR-07 | clipping flagged only at full scale; SNR needs pauses | poor input rated `Usable` | measured and documented (E-03, E-04) | full | analyzer version change | open |
| F88-1 | JSON `f64` drift (≤ 1 ulp and a fixed point for produced values; up to 2 ulps and not always a fixed point for arbitrary `f64`) | serialized values not bit-exact | pinned test on produced values | a few ulps | `float_roundtrip` feature | open |
| R-1 | revocation-lock invariant (M4) not testable without a hook | a regression would go unnoticed by tests | invariant doc and code review | until a hook is approved | test hook | accepted limitation |
| R-2 | `Verified` is local to `refresh` | other write paths rely on per-path checks | per-path verification | convention | optional refactor | accepted |
| R-4 | `SweepReport` has no integrity-blocked count | observability | `status().blocked`, audit | — | API change | open |
| R-5 | fingerprints hash the `Debug` form | unstable across Rust versions if ever persisted | no persistence | none today | before any persistence | accepted |
| R-6 | integrity failures are audited as `ProfileUpdateRefused` | audit precision | reason fields | — | API change | open |
| E-15 | no creator | creation untested | contracts only; `create` not served | — | D6 follow-up | deferred |

## 7. Deferred work and D5 placement

**D5 status:**
* approved in principle (plan §21) and designed (plan §4);
* deferred by the owner out of 8.7 "to a later phase";
* **no slot exists**.

**Candidate (proposal only; not approved; not implemented):**

| Field | Proposal |
|---|---|
| Name | **Phase 8R: voice runtime integration** (before Phase 9, speech delivery and playback) |
| Scope | the plan §4 design: `VoiceState` in the runtime core; `VoiceJobPool` (bounded queue, bounded supervised workers, deadlines, cancellation tokens, generation, abandonment shared with Phase 7); policy checked before queueing and again in the worker; the `voice_*` facade grouped API; `EventPayload::Voice` (operational events; representations never in events); enforcement of `VoiceResourceLimits` job and queue fields; library calls kept internal or documented as unauthorized |
| Dependencies | Phase 7 runtime (supervision, abandoned-worker cap), the facade, event bus; Phase 8 contracts unchanged; no new crates |
| Risks | touching closed Phase 7 code; public API growth; threading model; event privacy |
| Acceptance | the D5-dependent §14 rows (T-03 and the job parts of T-04…T-07 and T-09); VR-03 and VR-05 closed; consent withdrawal is pushed to the voice state (`update_consent`, plan §11) instead of being polled; Phase 7 regression gates unchanged; independent review |
| Prerequisite | owner approval of the slot and a stage plan, as for 8.7 |

**Other deferred work:**
* the D6 scripted creator;
* plan §20 items: live-stream characterization, models, persistence and
  others;
* owner-decision items F88-1, VR-07, R-4 and R-6.

## 8. Next-phase prerequisites

1. **Owner:** approve a push of the local commits to the branch and
   `main`, then confirm CI.
2. **Owner:** decide D5 placement (above).
3. **Owner:** decide F88-1, VR-07, R-2, R-4, R-6, A-2 and A-8, or accept
   them.
4. **Any integrator** linking `ce-voice` directly must:
   * supply a truthful `ConsentSource`;
   * use `VoiceLifecycle` for every subject-bound operation;
   * treat direct library calls as unauthorized (VR-03);
   * report withdrawal as `ConsentState::Revoked` from its
     `ConsentSource`, and call `sweep` periodically: that is what erases
     the data after a withdrawal no operation has observed (A-1).
