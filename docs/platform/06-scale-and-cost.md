# 06 · Scale and cost

Every number here is an **estimate from stated assumptions**. R1 benchmarks
on our own hardware replace them, and the cost model is then kept as a live
spreadsheet fed by production metering.

## 1. Scaling design

**Cells.** Each region is split into independent **cells** (a cell ≈ one
set of edge, media, conversation and inference capacity for roughly
10,000–20,000 concurrent users). A conversation lives entirely inside one
cell. Cells share nothing on the realtime path, so:
- capacity grows by adding cells (no global bottleneck);
- a failure or a bad deploy affects one cell, not everyone;
- deploys roll cell by cell.

**Stateless where possible.** Edge, inference pools and control services are
stateless and scale on load. The conversation actor is the only realtime
state, checkpointed each sentence to Valkey, so another node resumes it in
under two seconds after a failure.

**No database on the hot path.** Account and voice-type data are loaded once
at join and cached in the actor; usage is emitted as events.

**Per-connection efficiency.** Rust async services hold tens of thousands of
connections per node with small memory per connection; 100,000 control
connections fit on a handful of edge nodes.

## 2. Workload at 100,000 people at once

Assumptions (to be replaced by measurement):

| # | Assumption | Value |
|---|---|---|
| A1 | People in conversations at once (peak) | 100,000 |
| A2 | People per conversation (average) | 2 (conferences counted separately) |
| A3 | Share of time each person is speaking | 40 % |
| A4 | Concurrent speech streams (A1 × A3) | **40,000** |
| A5 | Sentences per minute of speech | ~15 |
| A6 | Finished sentences per second (A4 × A5 / 60) | **~10,000 /s** |
| A7 | Translated output tokens per minute of speech | ~220 |
| A8 | Translation output (A4 × A7 / 60) | **~150,000 tokens/s** |
| A9 | Cascade share: cache / NMT / LLM (early, conservative) | 15 % / 35 % / 50 % |
| A10 | Recognition share: CPU streaming / GPU Europe model / GPU multilingual | 30 % / 40 % / 30 % |
| A11 | Synthesised audio (listeners hear ≈ speakers' time) | 40,000 real-time streams |

## 3. Capacity estimate (server-side, nothing on devices yet)

| Pool | Estimate | Unit price assumption | Cost per hour |
|---|---|---|---|
| LLM translation (~75k tokens/s + prefill) | 15–30 H100-class GPUs | $2–3 per GPU-hour | $30–90 |
| GPU recognition (28k streams) | 100–320 L4-class GPUs (Parakeet-class is far cheaper per stream than Whisper-class) | $0.5–0.8 | $50–250 |
| CPU recognition (12k streams) | ~1,200 cores | $0.01–0.04 per core-hour | $12–48 |
| NMT drafts and finals | ~1,000 cores | same | $10–40 |
| Voice synthesis + shaping (40k streams) | 2,000–4,000 cores | same | $20–160 |
| Media edge + conversation actors | 1,000–2,000 cores | same | $10–80 |
| Control plane, databases, events, observability | — | — | $10–30 |
| **Subtotal** | | | **$142–698 / hour** |
| With 1.5× headroom for peaks and failover | | | **$213–1,047 / hour** |

Per minute of translated speech (A4 × 60 = 2.4 million speech-minutes per
hour): **about $0.0001–0.0004 of server compute per spoken minute.**

Monthly at this peak, with autoscaling (average load ≈ 40 % of peak):
**roughly $60,000–300,000 per month** of infrastructure for a service
sized for 100,000 people at once.

Comparison, same minute through paid providers at typical public list
prices (verified in R0; prices change): speech-to-text about $0.006–0.024,
machine translation about $0.02 (≈900 characters), premium voice about
$0.05–0.30. Together **about $0.08–0.35 per spoken minute**, i.e. two to
three orders of magnitude more than self-hosted compute. This is the core
economic case for O-01, before counting the engineering team, editors and
data licences (see §7).

## 4. Cost levers (in order of impact)

| Lever | Effect | Notes |
|---|---|---|
| **Device offload** (VAD, endpointing, voice synthesis + shaping, OCR, offline packs, later recognition on capable phones) | voice pool −50 to −70 %; recognition −20 to −50 % over time | the single biggest lever; also lowers latency |
| **Send only speech** | recognition and media −40 to −60 % vs streaming silence | device VAD |
| **Cascade** (cache → NMT → LLM, routed per sentence) | LLM tokens −50 % or more as the router and distilled students improve | quality gate decides the routing thresholds |
| **Distilled students** (own small NMT from the LLM) | moves traffic from GPU to CPU | owned models, no licence fees |
| **CPU streaming recognizers** for top languages | cheapest recognition | extend sherpa coverage where models exist or we train them |
| **Batching + quantisation + prefix caching + speculative decoding** | 2–4× throughput per GPU | standard serving practice |
| **Translate once per language** (conferences) | cost ∝ languages, not listeners | 10,000 listeners in 8 languages cost the same as 8 |
| **Right place to buy compute** | CPU on bare metal (e.g. Hetzner/OVH class) is several times cheaper than hyperscaler list price; GPUs from specialised GPU clouds with 1-year reservations for the baseline, on-demand for peaks, spot for batch (evaluation, training) | multi-provider via Kubernetes; decision D-07 |
| **Follow the demand** | predictive autoscaling per region on daily patterns; warm pools sized to model load time | GPUs scale 10–15 min ahead of the curve |

## 5. Autoscaling

- KEDA scalers on: queue depth per pool, GPU utilisation, batch wait time,
  active streams per pod, p95 latency per layer.
- Predictive component: last 4 weeks' curve per region and weekday,
  scaled ahead by model warm-up time.
- Minimum warm capacity per cell so a sudden spike gets the step-down path
  (NMT, base voice) rather than failures while GPUs warm up.
- Scale-down is gradual and drains conversations (actors migrate at
  sentence boundaries).

## 6. Launch-scale cost (first region, first months)

> The owner chose the **lean launch** first (M-07): own small models on one
> CPU server at about $0–20 per month, see [13](13-lean-launch.md). The
> table below is the next step, when GPUs are added.

| Item | Example | Monthly estimate |
|---|---|---|
| GPU servers | 2 × L40S-class (LLM + GPU recognition), reserved | $1,500–3,000 |
| CPU servers | 4–6 bare-metal servers (edge, media, actors, CPU models, databases) | $400–1,500 |
| Managed PostgreSQL + backups, object storage, bandwidth, monitoring | — | $300–800 |
| **Total** | supports a few hundred to ~1,000 people at once | **≈ $2,200–5,300** |

Cost grows roughly linearly with concurrency from there, minus the levers.

## 7. Full cost of ownership (not only servers)

| Item | Why it cannot be skipped |
|---|---|
| Engineering team (see [10 §9](10-engineering-operations.md)) | the dominant cost in the first years |
| Native-speaker editors and reviewers (locale packs, evaluation, phrase cache) | O-16 quality and "local and current" language |
| Licensed data (parallel text, speech for fine-tuning, voice actors) | commercial rights for training |
| Security and compliance (pen tests, SOC 2, ISO 27001, DPO, legal review) | business customers require them |
| App stores (up to 30 % / 15 % on in-app subscriptions), payment fees | pricing must account for them |
| Support and operations (24/7 on-call once business customers rely on it) | service-level commitments |

## 8. Pricing implication (input to the owner's decision D-19)

With server cost per spoken minute in the $0.0001–0.0004 range, a free tier
with a generous monthly allowance is affordable, subscriptions carry high
margins, and the API can undercut provider-assembled competitors while
staying profitable. The business model is a decision for the owner; this
plan keeps **cost per minute** as a first-class metric on every dashboard so
pricing is always based on real numbers.
