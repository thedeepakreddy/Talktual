# Phase 8.7–8.9 traceability matrix

Written before any 8.8 or 8.9 implementation (gate G0 of the
three-phase execution blueprint). Status is updated as gates close.

**Sources:**
* `phase-8-plan.md`: §5 module plan, §12 threat model, §13 resources,
  §14 testing matrix, §15 evaluation plan, §18 sequence, §19 risks,
  §20 deferred items, §21 decisions;
* the 8.4–8.7 reports and `phase-8-progress.md`;
* the owner's Phase 8 Completion Plan (§3, §4 and Appendix B: the 8.7
  acceptance gate);
* the owner's three-phase blueprint (gates G0–G4; 8.9 scoped to Phase 8
  and its integration boundaries and dependencies).

**What the sources name.** §18 is the only place that names 8.8 or 8.9:
"8.8 hardening, evaluation, docs → 8.9 audit/handoff".
* §15 is the only section that specifies **evaluation** concretely.
* §14 and §12 are whole-phase matrices.
* Rows below marked *interpretation* map a §18 heading onto
  repository conventions; they are not invented requirements.

**Status key:**
* **done**: implemented, with the evidence named;
* **open**: in scope, not yet done;
* **D5**: needs the deferred runtime job service;
* **deferred**: out of scope by an owner decision, recorded;
* **n/a**: precondition absent, recorded.

## 1. Gate G1: 8.7 acceptance (Completion Plan §4)

| ID | Requirement | Evidence location | Status |
|---|---|---|---|
| A-01 | F-1: structural no-unverified-write-back guarantee, with regression evidence | `lifecycle/profiles.rs` `refresh`/`verify`; `lifecycle_compare.rs` `f1_*` | done (`phase-8-7-review.md`) |
| A-02 | F-2: deterministic race schedules that reach the linearization boundary | `lifecycle_compare.rs` `f2_*`; `tests/common/mod.rs` gates | done (`phase-8-7-review.md`) |
| A-03 | F-3: status and refresh docs accurate everywhere | progress ledger, 8.7 report, `voice-comparison.md` | done (`phase-8-7-review.md`) |
| A-04 | Fresh re-review of source, tests and diffs; Stage E disposition recorded | `phase-8-7-review.md` | done (`phase-8-7-review.md`) |
| A-05 | 8.1–8.6 regressions, `verify.sh`, MSRV, targets and `cargo deny` rerun; exact results recorded | `phase-8-7-review.md` | done (`phase-8-7-review.md`) |

## 2. Gate G2: 8.8 hardening, evaluation and documentation

### 2.1 Evaluation (§15, with §5 `eval`)

| ID | Source | Requirement | Planned implementation and evidence | Status |
|---|---|---|---|---|
| E-01 | §15 Analysis | known f0 across 80–400 Hz: pitch error in Hz and % | `ce_voice::eval`; tables in `phase-8-evaluation.md`; pinned test | done (`eval.rs`, `phase-8-evaluation.md`, `tests/evaluation.rs`) |
| E-02 | §15 Analysis | jitter and level variation | same | done (`eval.rs`, `phase-8-evaluation.md`, `tests/evaluation.rs`) |
| E-03 | §15 Analysis | noise at set SNRs; monotone degradation with noise | same; monotonicity asserted | done (`eval.rs`, `phase-8-evaluation.md`, `tests/evaluation.rs`) |
| E-04 | §15 Analysis | clipping | same | done (`eval.rs`, `phase-8-evaluation.md`, `tests/evaluation.rs`) |
| E-05 | §15 Analysis | voiced-ratio accuracy | same (ground truth from built signals with known voiced spans) | done (`eval.rs`, `phase-8-evaluation.md`, `tests/evaluation.rs`) |
| E-06 | §15 Analysis | correct rejection of silence-only and noise-only input | same | done (`eval.rs`, `phase-8-evaluation.md`, `tests/evaluation.rs`) |
| E-07 | §15 Representation | determinism | same | done (`eval.rs`, `phase-8-evaluation.md`, `tests/evaluation.rs`) |
| E-08 | §15 Representation | dimension and version validation | same (an evaluation summary of the existing validations) | done (`eval.rs`, `phase-8-evaluation.md`, `tests/evaluation.rs`) |
| E-09 | §15 Representation | compatibility matrix | same | done (`eval.rs`, `phase-8-evaluation.md`, `tests/evaluation.rs`) |
| E-10 | §15 Representation | cost per second of audio | measured by the example, reported, **not pinned** (timing is machine-dependent) | done (measured by `evaluate_voice`; not pinned) |
| E-11 | §15 Similarity | same-generator vs different-generator score separation, **on synthetic signals only** | same | done (`eval.rs`, `phase-8-evaluation.md`, `tests/evaluation.rs`) |
| E-12 | §15 Similarity | incompatible pairs rejected | same | done (`eval.rs`, `phase-8-evaluation.md`, `tests/evaluation.rs`) |
| E-13 | §15 Similarity | calibration stated as absent | same (`calibrated: false`, `UncalibratedMeasure`) | done (`eval.rs`, `phase-8-evaluation.md`, `tests/evaluation.rs`) |
| E-14 | §15 Enrollment | lifecycle and policy behaviour; no quality claims | same (scenario outcome table) | done (`eval.rs`, `phase-8-evaluation.md`, `tests/evaluation.rs`) |
| E-15 | §15 Creation | creation behaviour with the scripted creator | **no creator exists.** D6 approved contracts plus a scripted creator, but plan 8.6 was re-scoped by the owner (Option A) and no creator was built. Building one is not 8.8 scope. | n/a, recorded in the risk register |
| E-16 | §15 | all data synthetic and generated in code; no download, no human voice | `ce_voice::synth` and `ce_audio_intel::synth` only | done (`eval.rs`, `phase-8-evaluation.md`, `tests/evaluation.rs`) |
| E-17 | §15 | results in `phase-8-evaluation.md`, labelled synthetic | new document | done (`phase-8-evaluation.md`) |
| E-18 | §15 | a pinned gate in `verify.sh` | `tests/evaluation.rs` in the voice step | done (`tests/evaluation.rs`, run by `verify.sh`) |
| E-19 | §5 | an `eval` module in `ce-voice` | `crates/ce-voice/src/eval.rs` | done (`eval.rs`, `phase-8-evaluation.md`, `tests/evaluation.rs`) |

### 2.2 Testing matrix audit (§14)

| ID | §14 row | Today | 8.8 action | Status |
|---|---|---|---|---|
| T-01 | Unit | DSP, config, state machine and policy tests | audit and cite | done (`phase-8-8-report.md` §4) |
| T-02 | Contract | `ce-core` voice contract tests; integrity; compatibility | audit serde round trips for every voice type; fill gaps | done: gap filled by `serde_roundtrip.rs` (completed after review V-1); finding F88-1 |
| T-03 | Integration (facade → runtime → worker → events) | no facade, runtime or `EventPayload` voice variant | none | D5 |
| T-04 | Lifecycle | enrollment, profile and grant transitions; job transitions absent | audit; job part is D5 | done (lifecycle part, `phase-8-8-report.md` §4) / D5 |
| T-05 | Concurrency | commit-lock schedules (F-2); no job pool | audit; job part is D5 | done (lifecycle part, `phase-8-8-report.md` §4) / D5 |
| T-06 | Cancellation | enrollment cancel only; no jobs | audit; job part is D5 | done (lifecycle part, `phase-8-8-report.md` §4) / D5 |
| T-07 | Fault injection | store, analyzer and representer faults; no queue or worker | audit; queue and worker part is D5 | done (lifecycle part, `phase-8-8-report.md` §4) / D5 |
| T-08 | Privacy, including absence of sensitive inference | audit-record, erasure and characteristic-registry tests | audit; fill gaps | done (`phase-8-8-report.md` §4); events, health and metrics are D5 |
| T-09 | Resource | lifecycle bounds and saturation; no job queue | audit; queue part is D5 | done (lifecycle part, `phase-8-8-report.md` §4) / D5 |
| T-10 | Regression | `verify.sh`, MSRV; Talktual gates when Talktual changes | run | done (`phase-8-8-report.md` §7) |
| T-11 | Cross-platform | 5 compile-only targets | run | done (`phase-8-8-report.md` §7) |
| T-12 | Repeated (×5) | ×10 per phase | run | done (`phase-8-8-report.md` §7) |

### 2.3 Hardening and documentation (§18 "hardening, docs"; *interpretation*)

| ID | Source | Requirement | Planned evidence | Status |
|---|---|---|---|---|
| H-01 | §12 | each threat's mitigation checked against code and tests; residuals stated; D5-dependent mitigations flagged | threat-model section of `docs/architecture/voice.md` | done (`voice.md` §4). The 8.9 audit found the consent-withdrawal gap (A-1); it is fixed by owner decision B (`lifecycle_consent_withdrawal.rs`). |
| H-02 | §19 | risk register brought up to date | `phase-8-8-report.md` | done (`phase-8-8-report.md` §6) |
| H-05 | 8.7 review R-1 | the revocation commit-lock property (mutation M4) pinned by a deterministic test | new `lifecycle_compare` test | limitation: not testable without a production hook (excluded by the F-2 guidance); invariant documented on `revoke_grant` (`phase-8-8-report.md` §5) |
| H-06 | 8.7 review R-3 | doc inaccuracies (8.7 report test counts and §8 table, completion-status severities, `privacy.md`, ledger and plan wording of 8.7) | docs | done |
| H-03 | §18 "hardening" | defects found by the T- and H- audits fixed within the approved architecture, with tests; anything beyond that is recorded, not built | `phase-8-8-report.md` | done: F88-2 and F88-3 fixed (docs); F88-1, F88-4, R-4 and R-6 recorded for owner decision (`phase-8-8-report.md` §5) |
| H-04 | owner decisions | preserved: dual scope, no budgets/rate limits/rounding, FNV is not cryptographic, no persistence, no profile-to-profile or cross-subject comparison; reconstruction and 1:1 risks documented | docs, plus a doc-contract test where one exists | done (`voice.md` §6 VR-01…VR-04; decisions unchanged) |
| DOC-01 | §18 "docs"; repository convention (one `docs/architecture/<area>.md` per area) | a voice architecture document describing actual behaviour: modules, contracts, lifecycle, policy, integrity, threat model, limitations, commands | `docs/architecture/voice.md` | done (`docs/architecture/voice.md`) |
| DOC-02 | convention | phase report and progress ledger | `phase-8-8-report.md`, `phase-8-progress.md` | done (`phase-8-8-report.md`, `phase-8-progress.md`) |

**Excluded (owner decisions):** comparison budgets, rate limits and
rounding; cryptographic integrity (D7); persistence (D3);
profile-to-profile and cross-subject comparison; real generation,
identity models and datasets (gate); the runtime job service (D5, §3).

## 3. Gate G3: 8.9 audit and handoff

§18 says "audit/handoff". The owner scoped it to Phase 8 deliverables and
their integration boundaries and dependencies. Repository convention
(Phases 4–7) is an audit document, a handoff document, a ledger and a
closure document.

| ID | Requirement | Planned evidence | Status |
|---|---|---|---|
| X-01 | independent audit of the whole Phase 8 change set against this matrix (reviewer in a fresh context) | `phase-8-audit.md` | done: audit NOT ACCEPTED on A-1; after owner decision B and the fix, the independent re-check is ACCEPTED WITH LIMITATIONS (`phase-8-9-recheck.md`) |
| X-02 | verification matrix: build, test, lint, `cargo deny`, MSRV and targets; executed vs compile-only vs ignored | `phase-8-audit.md` | done (`phase-8-audit.md` §4) |
| X-03 | handoff: architecture map, contracts, lifecycle, grants, scopes and consent, commands, operational constraints | `phase-8-handoff.md` | done (`phase-8-handoff.md` §2, §3; audit corrections A-3 to A-5 applied) |
| X-04 | evidence index: claims mapped to files, tests, logs, CI and the exact SHA | `phase-8-handoff.md` | done (`phase-8-handoff.md` §5) |
| X-05 | risk register, accepted limitations, deferred work, D5 status, next-phase prerequisites | `phase-8-handoff.md` | done (`phase-8-handoff.md` §6 to §8, including A-1, A-2 and A-8) |
| X-06 | accurate ledger and explicit final disposition | `phase-8-progress.md`, `phase-8-closure.md` | done: `phase-8-progress.md` and `phase-8-closure.md` (Phase 8 closed, accepted with limitations) |

## 4. D5

| ID | Requirement | Status |
|---|---|---|
| D5-01 | Find the D5 record and its approved slot. Record: `phase-8-plan.md` §21 D5 (approved), §4 design, §18 (in 8.7); the owner deferred it out of 8.7 "to a later phase" without naming one. **No slot exists** (repository-wide search; `phase-8-completion-status.md` §6). | done: no slot |
| D5-02 | Propose a candidate phase (name, scope, dependencies, risks, acceptance) and leave it deferred pending approval | in `phase-8-handoff.md` | done (proposal in `phase-8-handoff.md` §7; not approved) |
| D5-03 | Do not implement D5 in this assignment | in force |
