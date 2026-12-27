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
  median, and 13 ms in the slowest of 20 trials.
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
