# Phase 8 closure

* **Disposition: Phase 8 is CLOSED — ACCEPTED WITH LIMITATIONS.**
* **Basis:** the independent re-check (`phase-8-9-recheck.md`) of the
  fix for the only material audit finding (A-1). It sits on the 8.7
  Stage E review, the 8.8 review and the whole-phase audit, all in fresh
  contexts.
* **Code state at closure:** `1d6bf848d64d16337a28f76863ce7d4f1e05300d`,
  the last code change. This document and the final ledger are added in
  the commit after it.
* **Branch:** `claude/youthful-cannon-l2se16`. Every commit after
  `c273872` (= `origin/main`) is local; a push needs owner approval.

## 1. Gates

| Gate | Result | Evidence | SHA |
|---|---|---|---|
| G0 Baseline and specification | baseline `c273872` verified; traceability matrix written before code | `phase-8-traceability.md` | `370e2d2` |
| G1 8.7 fresh review and Stage E | **ACCEPTED WITH LIMITATIONS** (F-1, F-2 and F-3 closed; R-1…R-7) | `phase-8-7-review.md`, `evidence/phase-8-7/` | reviewed `c273872`; recorded `53e3972` |
| G2 8.8 hardening, evaluation and docs | **ACCEPTED WITH LIMITATIONS** (V-1…V-10, all addressed) | `phase-8-8-report.md`, `phase-8-8-review.md`, `phase-8-evaluation.md`, `evidence/phase-8-8/` | `08296d0`, reviewed `7f8f627`, follow-up `4062ac8` |
| G3 8.9 audit and handoff | audit **NOT ACCEPTED** on A-1. Owner decision **B**; fixed; independent re-check **ACCEPTED WITH LIMITATIONS** | `phase-8-audit.md`, `phase-8-9-recheck.md`, `phase-8-handoff.md`, `evidence/phase-8-9/` | audit `f8a1a48`; fix `b4f0d7a`; re-check `b4f0d7a`; follow-up `1d6bf84` |
| G4 Phase 8 closure | this document | — | the commit adding it |

**After the re-check:** its Low findings C-1, C-2 and C-13 were fixed
in `1d6bf84`, with tests, and C-3, C-5 and C-8 to C-12 were corrected or
recorded. That follow-up was verified by a full `verify.sh` and MSRV run
(§2). It was not reviewed again separately. It is small and confined to
`apply_withdrawals`, sweep's consent poll, two tests and documentation.

## 2. Final verification (at `1d6bf84`)

| Check | Command | Result | Kind |
|---|---|---|---|
| All gates | `scripts/verify.sh` | **exit 0**, "all gates passed" | executed |
| Format and lint | inside `verify.sh`: `cargo fmt --check`, `cargo clippy --all-targets --all-features -D warnings` | clean | executed |
| Tests, default features | inside `verify.sh` | **583 passed, 0 failed, 7 ignored** | executed |
| Tests, all features and doctests | inside `verify.sh` | **590 passed, 0 failed, 7 ignored** | executed |
| Voice release gates | `cargo test --release -p ce-voice` (inside `verify.sh`) | **132 passed** | executed |
| Phase 3–7 release gates | inside `verify.sh` | 51 passed (11 + 2 + 1 + 2 + 35), unchanged | executed |
| rustdoc | inside `verify.sh`, warnings denied | clean | executed |
| Cross targets | iOS, Android, Windows MSVC, macOS, wasm32 | pass | **compile-only** |
| Supply chain | `cargo deny check` | advisories, bans, licenses and sources ok | executed |
| MSRV 1.85 | `cargo +1.85.0 test --workspace --all-targets` | **exit 0; 583 passed, 0 failed, 7 ignored** | executed |
| Dependencies | `git diff c273872 1d6bf84 -- Cargo.toml Cargo.lock 'crates/*/Cargo.toml'` | empty | inspected |

* **Ignored (7):** the pre-existing Phase 7 audit reproductions `r1`…`r7`.
* **Evidence:** `evidence/phase-8-9/verify-final.txt` and
  `msrv-final.txt`.
* **Not run:**
  * CI on any commit after `c273872` (not pushed; acceptance never rests
    on CI);
  * the Talktual app and adapter gates (untouched);
  * non-x86_64 runtime;
  * real-speech evaluation (none is claimed).

**Growth in test counts since the pushed baseline (562 / 569):**
* +10 evaluation tests;
* +4 serde round-trip tests;
* +7 consent-withdrawal tests.

## 3. Owner decisions and constraints (all preserved)

| Constraint | Status | Evidence |
|---|---|---|
| Same-subject comparison needs `compare` **and** `extract_representation` | preserved | audit §8; mutation A1 killed |
| No comparison budgets, rate limits or rounding | preserved (absent) | audit §8 |
| D7: no cryptographic integrity; FNV is not tamper-proof | preserved, and never claimed otherwise (V-5 wording fixed) | `voice.md` VR-04 |
| No persistence, profile-to-profile or cross-subject comparison | preserved | audit §8 |
| No unapproved dependency or API change | preserved. The only public additions are the plan-§5 `eval` module and `ce-voice` itself. The A-1 fix adds crate-private items only. | re-check §2; manifest diffs empty |
| D5 not implemented | preserved. Candidate "Phase 8R" is proposed only. | `phase-8-handoff.md` §7 |
| Consent-withdrawal behaviour | changed **by owner decision B**, to match plan §11 | `voice.md` VR-08; `lifecycle_consent_withdrawal.rs` |
| Phase 7 and earlier crates untouched | preserved | audit §3 |

## 4. Accepted limitations carried forward

* **VR-01 and VR-02** (owner-accepted): comparison is
  extraction-equivalent, and is a possible 1:1 verification primitive.
* **VR-03:** library calls enforce no grant (until D5).
* **VR-04:** FNV is not tamper-proof (D7).
* **VR-05:** no job service (D5).
* **VR-06:** synthetic evidence only.
* **VR-07:** clipping and SNR detector blind spots.
* **VR-08 timing and edge cases:**
  * erasure happens at the next lifecycle call or `sweep`, so hosts must
    sweep;
  * C-3: an incomplete erasure needs a host retry;
  * C-5: a profile re-anchored to another session's grant is erased
    only with that session's grants, or by `end_session`.
* **VR-09 (A-2):** a use-limited anchor grant's last use suspends the
  profile.
* **A-8:** `list_profiles` skips integrity failures without blocking.
* **F88-1:** JSON `f64` drift.
* **R-1:** the revocation-lock invariant (M4) is verified by review
  only.
* **R-2, R-4, R-5, R-6:** from the 8.7 review.
* **E-15:** creation is not evaluated (no creator, D6).
* **Cross targets** are compile-only; the snapshot is tied to x86_64.

## 5. Deferred work and next-phase prerequisites

See `phase-8-handoff.md` §7–§8. In short:
* **D5 slot:** the proposal is "Phase 8R: voice runtime integration",
  before Phase 9.
* **Owner decisions:** F88-1, VR-07, R-2, R-4, R-6, A-2 and A-8.
* **Push:** the owner must approve pushing these local commits to the
  branch and to `main`, and then confirm CI on the pushed head.
