# Talktual platform plan

Status: **proposal for the owner's approval** (2027-01-02). Nothing in this
plan is built, downloaded or deployed until the owner approves it and the
decisions in [12-decisions-and-risks.md](12-decisions-and-risks.md).

## What we are building

Talktual removes the language barrier between any two people, or a whole
room, in real time: you speak your language, the other person hears theirs,
in a voice shaped like yours, about a second later. It works for a tourist in
a Budapest taxi, a doctor and a patient, a call centre, a conference with
thousands of listeners, and any developer who builds on the API.

It is not a "translation app" with buttons and language menus. It already
knows your language (your account), detects the other person's, and gets out
of the way.

## The owner's requirements (verbatim intent, numbered for traceability)

| # | Requirement | Where it is answered |
|---|---|---|
| O-01 | Build our own: no third-party translation, voice or speech providers | 02, 04 |
| O-02 | Layered engine: voice, meaning, language detection, translation | 03 |
| O-03 | Voice: **no cloning model**; a small voice model plus sound processing shaped to each user's voice type (decided 2027-01-02) | 03 §L7, 04 §5 |
| O-04 | Account stores language and voice sample; next time nothing to select | 01 §4, 02 §6 |
| O-05 | Must not feel like a traditional translation app | 01 |
| O-06 | Fast; remove repetitive steps before translating | 01 §3, 05 |
| O-07 | Core: voice translated device to device in real time | 02 §4.1, 03, 05 |
| O-08 | Also traditional translation on the same device | 01 §2 (Face to face) |
| O-09 | For all 8 billion people; the Budapest problem is the reference case | 01, 04 §8 |
| O-10 | Ultra-low latency | 05 |
| O-11 | Businesses too: conferences, customer service, meetings, more | 09 |
| O-12 | Lens: translate pictures | 03 §L10, 01 §2 |
| O-13 | AIR: listen to the surroundings, several languages, a different voice per speaker, real time | 03 §L9, 01 §2 |
| O-14 | Industry grade; 100,000 people at once and able to grow far beyond | 06, 10 |
| O-15 | Next-level user experience: simple, time saving | 01 |
| O-16 | Next-level translation quality: natural, local, current, by meaning | 03 §L5–L6, 04 §3 |
| O-17 | Everything from the "what else did I miss" list (all accepted) | 01, 07, 08, 09, 10 |
| O-18 | Cost efficient: less money, top-grade output | 06 |
| O-19 | Rust first; top-level engineering | 02 §8, 10 |

## Documents

| File | Contents |
|---|---|
| [01-product.md](01-product.md) | Users, modes, the experience step by step, accessibility, languages |
| [02-architecture.md](02-architecture.md) | The whole system: services, data flows, protocols, data, regions, Rust stack, what happens to today's code |
| [03-engine-layers.md](03-engine-layers.md) | Each engine layer: input, output, method, latency, fallback, quality gate |
| [04-models.md](04-models.md) | Model candidates per layer, licences, serving, updates, language coverage |
| [05-latency.md](05-latency.md) | The latency budget and every technique used to meet it |
| [06-scale-and-cost.md](06-scale-and-cost.md) | Capacity for 100,000+ at once, autoscaling, regions, the cost model |
| [07-security-privacy.md](07-security-privacy.md) | Threat model, encryption, GDPR, voice data, children, compliance |
| [08-clients.md](08-clients.md) | Web, iPhone, Android, the shared Rust core, offline packs, instant join |
| [09-business-platform.md](09-business-platform.md) | API, SDKs, conferences, telephony, meetings, glossaries, admin, billing |
| [10-engineering-operations.md](10-engineering-operations.md) | Repository, standards, testing, CI/CD, observability, operations, quality programme, team |
| [11-roadmap.md](11-roadmap.md) | Stages, exit criteria, what the owner tests at each stage |
| [12-decisions-and-risks.md](12-decisions-and-risks.md) | Decisions the owner must make, ADRs to write, risk register |
| [13-lean-launch.md](13-lean-launch.md) | **The chosen start (Option B):** own small models on one ~$0–20/month server, then grow into the full plan |
| [14-model-audit.md](14-model-audit.md) | Step L0 result: own models per language (translation, recognition, voice), licences, gaps, shortlist for approval |

## Principles (every design choice is checked against these)

1. **The conversation comes first.** Latency, accuracy and calm UX beat
   features. A feature that slows the core path does not ship.
2. **Honest output.** Never pass off a failed or uncertain translation as a
   good one. Numbers, prices and names are verified, not hoped for. This is
   the engine's existing "no false success" rule, kept.
3. **Do work once, as close to the user as possible.** On the device when it
   can, in the nearest region when it cannot; translate once per language,
   not once per listener.
4. **Cheapest adequate method first.** Cache, then small model, then large
   model, chosen per sentence by measured need.
5. **Privacy by default.** Nothing said is stored unless the user turns it
   on. Voice profiles are a few numbers, encrypted, deletable.
6. **Rust first.** Services, engine, media, the shared client core and most
   inference are Rust. Where a non-Rust engine is measurably better (for
   example GPU language-model serving), it runs behind a Rust boundary,
   decided by benchmark and recorded in an ADR.
7. **Build on what exists.** The Communication Engine (about 160,000 lines
   of Rust, 41 ADRs, 15 phases) is the core of the new platform, not a
   prototype to throw away.
8. **Evidence over claims.** Every latency, quality and cost number in this
   plan is a target or an estimate until a benchmark replaces it. The plan
   says which.

## Reading guide for the owner

Read 13 (how we start: own models on one small server), 01 (what users
get), then 11 (the order we build it in), then 12 (what you must decide).
The rest is the engineering detail behind them.
