# Performance at the candidate (CE-P15-R004)

* **Scope of these numbers.** They are measurements of this code on this
  machine. They are not targets, guarantees or claims about other hardware.
* **No thresholds.** None is approved (owner item A-6), so nothing here
  passes or fails.
* **Scripted pieces.** Every recognition used CE's scripted recognizer.
  Nothing here describes the real speech model, real microphones or real
  networks.

## Environment

* **Machine.** Linux 6.18 x86_64 container; 4 logical CPUs (Intel Xeon @
  2.10 GHz); 15.7 GiB. It is shared, so expect scheduler noise in the
  maximums.
* **Toolchains.** Rust 1.97.0, the pinned toolchain; Node v22.23.5.
* **Builds.** Every program ran in release mode: the scripted bridge
  example and the workspace examples.
* **Workload.** Synthetic. Each program says what it generates; nothing is
  recorded from a person.

## Method 1 — through the bridge: `node e2e/ce-perf.mjs`

* **Prerequisite.** Build the release scripted bridge first: `cargo build
  --release --example scripted_bridge` in `adapters/talktual-bridge`.
* **How it runs.** One bridge process on loopback, driven by Node's
  built-in WebSocket client.
* **Repeats.** Each block runs three times, so the spread between runs is
  visible.

| Block · run | n | mean | p50 | p95 | p99 | max |
|---|---|---|---|---|---|---|
| A · API `system.health` round trip · 1 | 2000 | 0.076 | 0.073 | 0.104 | 0.200 | 0.592 |
| A · API `system.health` round trip · 2 | 2000 | 0.066 | 0.064 | 0.096 | 0.235 | 0.681 |
| A · API `system.health` round trip · 3 | 2000 | 0.062 | 0.058 | 0.079 | 0.162 | 2.46 |
| B · Lab socket open → `ready` · 1 | 20 | 2.50 | 2.34 | 3.54 | 3.54 | 3.54 |
| B · Lab socket open → `ready` · 2 | 20 | 2.75 | 2.72 | 5.04 | 5.04 | 5.04 |
| B · Lab socket open → `ready` · 3 | 20 | 2.48 | 2.47 | 3.85 | 3.85 | 3.85 |
| C · `stop` → `final`, paced audio (scripted) · 1 | 20 | 3.75 | 0.921 | 12.96 | 12.96 | 12.96 |
| C · `stop` → `final`, paced audio (scripted) · 2 | 20 | 3.92 | 1.08 | 13.11 | 13.11 | 13.11 |
| C · `stop` → `final`, paced audio (scripted) · 3 | 20 | 5.95 | 1.01 | 12.67 | 12.67 | 12.67 |
| D · `stop` → `final`, burst at `ready` (scripted) · 1 | 20 | 301.02 | 301.01 | 305.04 | 305.04 | 305.04 |
| D · `stop` → `final`, burst at `ready` (scripted) · 2 | 20 | 299.91 | 300.63 | 305.56 | 305.56 | 305.56 |
| D · `stop` → `final`, burst at `ready` (scripted) · 3 | 20 | 300.78 | 301.19 | 305.76 | 305.76 | 305.76 |

Times are in milliseconds. With n = 20, p95, p99 and max are the same
sample.

* **A** — one request at a time, after 200 warm-up requests. It is the
  cost of the WebSocket frame, request validation, the project check and
  the health read: about 0.06–0.08 ms at the median.
* **B** — a new Lab connection to a ready recognition session: about
  2.5 ms at the median.
* **C** — what a browser does: 1 s of 16 kHz audio in 100 ms frames, sent at
  real time, then `stop`. The final arrived about 1 ms after `stop` at the
  median, and 13 ms in the slowest of 20 trials. The values fall in two
  groups (O-2).
* **D** — the same second of audio, sent at once the moment `ready`
  arrives. See observation O-1.

### Observation O-1 — the start-up window after `ready`

* **What happens.** Audio that arrives in the first ~300 ms after `ready`
  is kept, but the engine is not consuming yet. On `stop`, the bridge's
  drain waits until the engine has taken every frame. It did: consumed
  equalled pushed in every run.
* **The experiment.** A burst was sent at different delays after `ready`
  (scratch experiment, release build; a temporary log line in the drain
  was used and then removed):

| Burst sent after `ready` | `stop` → `final` |
|---|---|
| 0 ms | 301.5 ms |
| 100 ms | 158.7 ms |
| 200 ms | 57.7 ms |
| 300 ms | 12.7 ms |
| 500 ms | 11.7 ms |
| 1 000 ms | 12.1 ms |

* **Interpretation.** The delay does not grow with the burst's length:
  0.5 s, 1 s and 2 s bursts all took about 300 ms. It shrinks as the burst
  starts later. So it is the capture start-up after `ready`, not processing
  time.
* **Effect.**
  * No audio is lost.
  * A person who speaks within 300 ms of `ready` gets a final up to about
    300 ms later than otherwise.
  * Paced audio (block C) is not affected.
* **What is not established.** Which step of capture start-up takes the
  time has not been traced. Phase 15 changes no behaviour; this is
  listed for the owner in `risks.md` (R-9).

### Rerun at C1

The same probe, on a clean checkout of C1 (`5261ffb`) after the commit,
with the release build rebuilt at C1:

| Block · run | n | mean | p50 | p95 | p99 | max |
|---|---|---|---|---|---|---|
| A · API `system.health` round trip · 1 | 2000 | 0.075 | 0.071 | 0.102 | 0.252 | 0.476 |
| A · API `system.health` round trip · 2 | 2000 | 0.068 | 0.066 | 0.099 | 0.229 | 0.679 |
| A · API `system.health` round trip · 3 | 2000 | 0.066 | 0.061 | 0.085 | 0.214 | 2.76 |
| B · Lab socket open → `ready` · 1 | 20 | 2.81 | 2.58 | 4.63 | 4.63 | 4.63 |
| B · Lab socket open → `ready` · 2 | 20 | 2.40 | 2.39 | 3.14 | 3.14 | 3.14 |
| B · Lab socket open → `ready` · 3 | 20 | 2.32 | 2.24 | 2.93 | 2.93 | 2.93 |
| C · `stop` → `final`, paced audio (scripted) · 1 | 20 | 3.11 | 0.948 | 12.38 | 12.38 | 12.38 |
| C · `stop` → `final`, paced audio (scripted) · 2 | 20 | 4.94 | 1.06 | 13.02 | 13.02 | 13.02 |
| C · `stop` → `final`, paced audio (scripted) · 3 | 20 | 7.81 | 12.21 | 12.79 | 12.79 | 12.79 |
| D · `stop` → `final`, burst at `ready` (scripted) · 1 | 20 | 300.25 | 300.91 | 304.78 | 304.78 | 304.78 |
| D · `stop` → `final`, burst at `ready` (scripted) · 2 | 20 | 300.56 | 300.98 | 305.13 | 305.13 | 305.13 |
| D · `stop` → `final`, burst at `ready` (scripted) · 3 | 20 | 300.59 | 300.97 | 305.09 | 305.09 | 305.09 |

A, B and D agree with the first run. In run 3 of C the median moved to
12.2 ms: see O-2.

### Rerun at C2

The same probe on candidate C2 (`417dcde`, `README.md` §Candidate), with
the release build rebuilt at C2:

| Block · run | n | mean | p50 | p95 | p99 | max |
|---|---|---|---|---|---|---|
| A · API `system.health` round trip · 1 | 2000 | 0.090 | 0.076 | 0.174 | 0.410 | 0.674 |
| A · API `system.health` round trip · 2 | 2000 | 0.078 | 0.071 | 0.127 | 0.293 | 0.652 |
| A · API `system.health` round trip · 3 | 2000 | 0.070 | 0.064 | 0.099 | 0.257 | 0.768 |
| B · Lab socket open → `ready` · 1 | 20 | 3.04 | 2.81 | 4.39 | 4.39 | 4.39 |
| B · Lab socket open → `ready` · 2 | 20 | 2.33 | 2.33 | 3.16 | 3.16 | 3.16 |
| B · Lab socket open → `ready` · 3 | 20 | 2.39 | 2.31 | 3.05 | 3.05 | 3.05 |
| C · `stop` → `final`, paced audio (scripted) · 1 | 20 | 3.93 | 1.09 | 13.03 | 13.03 | 13.03 |
| C · `stop` → `final`, paced audio (scripted) · 2 | 20 | 4.84 | 1.01 | 12.75 | 12.75 | 12.75 |
| C · `stop` → `final`, paced audio (scripted) · 3 | 20 | 2.57 | 0.937 | 12.05 | 12.05 | 12.05 |
| D · `stop` → `final`, burst at `ready` (scripted) · 1 | 20 | 300.18 | 300.86 | 304.75 | 304.75 | 304.75 |
| D · `stop` → `final`, burst at `ready` (scripted) · 2 | 20 | 300.57 | 300.71 | 304.01 | 304.01 | 304.01 |
| D · `stop` → `final`, burst at `ready` (scripted) · 3 | 20 | 300.09 | 300.78 | 304.73 | 304.73 | 304.73 |

All four blocks agree with C1. C2 changed the phrasebook list and test
data, not a measured path. The ~12 ms values of O-2 appear again at p95.

### Observation O-2 — paced `stop` → `final` takes one of two values

* **What was seen.** The C samples fall in two groups: about 0.7–1.2 ms,
  or about 11.4–12.5 ms. Nothing fell in between.
* **How it was checked.** A scratch copy of the probe, outside the
  repository, printed the raw C samples of three more runs:

  ```
  1.0 12.1 0.7 0.9 0.9 1.0 11.9 1.0 0.9 0.9 12.2 0.9 0.9 0.8 0.9 12.5 0.8 1.1 0.8 1.2
  1.0 1.0 0.9 0.7 11.7 11.4 1.0 0.9 1.1 1.0 11.4 0.8 1.0 12.3 0.9 0.9 11.8 0.9 11.8 0.9
  0.9 0.8 0.7 1.0 0.9 0.9 1.0 1.0 0.9 0.9 0.8 0.9 0.9 0.8 1.1 12.3 0.9 12.2 12.1 0.9
  ```

  The slower group held 4, 6 and 3 of 20 samples. In C1's run 3 above it
  held at least 10 of 20, since the median is in it.
* **Not explained.** A step of about 11 ms suggests a periodic wait
  somewhere between `stop` and `final`. The code was not traced, so that
  is a lead, not a finding. Nothing was changed (Phase 15 is not a feature
  phase). Listed as `risks.md` R-14.
* **What it means for the browser.** It is at most about 12 ms more on top
  of the real model's own decoding. The scripted recognizer decodes in no
  time, so the step is the bridge's or the engine's, not a model's.

## Method 2 — the phase benchmark programs, rerun at the candidate

Each program is `cargo run --release -p <crate> --example <name>`. The
reports cited compare against their phase's earlier run on the same
machine.

| Program | Result at the candidate | Phase report value |
|---|---|---|
| `ce-conversation evaluate_conversation` (seed 2026, 400 utterances, 3 speakers) | error: bound 0.0 %, asserted 2.6 %, asserted 300 ms late 13.2 %, provider ±150 ms 7.9 %, none 100 %; assembler 128 µs per revision (40 000 revisions) | same error figures; 144 µs (and 127 µs in an earlier run) |
| `ce-memory memory_bench` (4 096 records) | record mean 6.1 µs, p99 14.1 µs; page of 256: 0.99 ms; REWIND step 1 s: 29–30 µs mean; rebuild 21.7 ms; erase 2.8 ms (verified, 0 remaining) | 6.4 / 18.2 µs; 1.06 ms; 33 µs; 22.7 ms; 3.4 ms |
| `ce-modality modality_bench` (20 000 inputs per row) | 0.23–0.43 µs mean, p99 ≤ 0.82 µs on every row | 0.24–0.38 µs mean |
| `ce-delivery delivery_bench` (scripted synthesizer) | controller tick p50 46 / 115 / 164 ns at 1 / 8 / 64 queued; request accepted p50 92 µs; residual after interrupt 120 ms (bound 130 ms) | Phase 9 report |
| `ce-orchestrate observer_overhead` (5 runs × 220 000 events) | 122 ns per event, sd 2 ns | Phase 7 report |

The full output of each program is reproducible with the command. `verify.sh`
runs most of them with their output discarded, as a gate that they still run.

## Not measured

The specification names these, and they are not claimed:

* **The real recognizer.** No model is present here (environment blocker;
  see `compatibility.md`).
* **Real devices.** Microphones, loudspeakers and cameras.
* **Networks.** Anything other than loopback.
* **Concurrency.** Many simultaneous sessions, and long soak runs beyond
  the repeats above.
* **Other machines.** Mobile and other operating systems.
* **Quotas.** There are none to test against (A-6).
