# 05 · Latency

## 1. Targets

Measured in production per language, per region, per device class. All are
**targets** until R1 benchmarks and the first production measurements
replace them.

| Moment | p50 target | p95 target |
|---|---|---|
| Speaker sees their own words appear (first partial) | ≤ 300 ms after they start | ≤ 500 ms |
| Listener sees a draft translation caption | ≤ 600 ms after the words | ≤ 1.0 s |
| **Listener hears the translation start** (end of sentence → first audio) | **≤ 900 ms** | **≤ 1.6 s** |
| Conference simultaneous mode (lag behind speaker) | ≤ 2.5 s | ≤ 4 s |
| Lens first overlay (camera steady) | ≤ 700 ms | ≤ 1.2 s |
| Join by QR or link until talking | ≤ 5 s | ≤ 10 s |
| Resume after a network drop | ≤ 2 s | ≤ 5 s |

For reference: professional simultaneous interpreters typically run 2–3
seconds behind a speaker; consecutive translation apps usually take several
seconds after each sentence.

## 2. Budget: end of sentence → first translated audio (p50)

| Step | Budget | How |
|---|---|---|
| Endpoint decision | 250 ms | adaptive semantic endpointing (L4): ends early when the clause is complete |
| Recognition final | 80 ms | streaming recognizer already has the text; final is a short rescoring |
| Meaning + protection | 20 ms | deterministic Rust, in-process |
| Translation first clause | 200 ms | LLM: prefix-cached context, speculative decoding; NMT draft in 60 ms for simple sentences |
| Voice first chunk | 120 ms | streaming synthesis from the first clause; shaping in-line |
| Server → listener network | 60 ms | regional media edge, WebRTC UDP |
| Listener jitter buffer | 60 ms | adaptive, minimum for the measured network |
| Slack | 110 ms | — |
| **Total** | **900 ms** | |

Uplink (speaker → server) happens **while the person is still speaking**,
so it is not in this budget except for the last 20–60 ms of audio.

## 3. Techniques

**Do less:**
- Send only speech (device VAD).
- Translate once per language (conferences), cache frequent phrases.
- Pick the smallest model that meets the quality gate for that sentence.

**Start earlier:**
- Stream everything: recognition partials, translation tokens, voice chunks.
- Speculative translation: translate the stable prefix while the speaker is
  still talking; at the endpoint only the tail is new. The final revises the
  draft if needed (engine revision model).
- Speak from the first clause, not the whole sentence, when the translation's
  first clause is stable (word order differences are handled by the LLM
  emitting clause-complete chunks).
- Warm paths: models loaded and warmed; per-conversation LLM prefix kept
  in cache between sentences.

**Move closer:**
- Regional edges; conversation anchored in the nearest region to both.
- Device synthesis when the listener's phone can do it: only text crosses
  the network.
- Device recognition for offline packs and, later, for capable phones.

**Never wait on the slow thing:**
- Deadlines on every inference call; if the LLM misses its deadline, the NMT
  final is used and marked (hedged requests, `ce-route`).
- No locks across network calls; bounded queues; backpressure to the draft
  path first (drafts dropped before finals, existing engine rule).
- Rust services with no garbage-collection pauses on the realtime path.

**Network:**
- WebRTC with Opus FEC and DTX; adaptive jitter buffer; TURN over TCP/443
  only when UDP fails.
- WebTransport (HTTP/3) for the control channel when supported (no
  head-of-line blocking).
- Connection pre-warming when the app opens (DNS, TLS, ICE gathering).

## 4. Measuring it

- Every segment carries timing spans through L1–L8 (timestamps only, no
  content), exported via OpenTelemetry; dashboards per language/region/
  device; alerts on p95 regressions.
- Synthetic probes in every region run scripted conversations every minute
  (recorded test speech) and measure end-to-end latency and correctness.
- CI latency regression test: the engine pipeline with scripted adapters
  must not exceed its per-layer budget (extends Phase 7 timing tests).
- Load tests at 1×, 2× and 5× expected peak before every capacity change.

## 5. Latency versus cost

| Lever | Latency effect | Cost effect |
|---|---|---|
| Smaller LLM / NMT for simple sentences | faster | cheaper |
| Prefix caching | faster | cheaper (less compute per sentence) |
| Speculative decoding | faster | slightly more compute, same GPU |
| Larger batches on GPUs | slower per request | cheaper; capped by the latency deadline (the batcher's max wait is 10–20 ms) |
| Device synthesis | faster | much cheaper |
| More regions | faster | more fixed cost; added only when a market's latency target is missed |
