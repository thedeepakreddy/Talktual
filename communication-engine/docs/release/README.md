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

* **C1** is the commit that adds this folder, together with the Phase 15
  code: `--print-config`, `scripts/candidate-identity.sh` and the browser
  and performance tests.
* **The next commit records C1's identity.** It runs
  `scripts/candidate-identity.sh` on a clean checkout of C1. That commit
  changes documentation only (this folder and the phase ledger), so it
  does not alter what was measured (ADR-0041 §Candidate and freeze).

<!-- The identity table of C1 is recorded here by the documentation-only commit that follows C1. -->
