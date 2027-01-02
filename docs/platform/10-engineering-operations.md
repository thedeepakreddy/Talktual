# 10 · Engineering and operations

## 1. Repository layout (monorepo, evolves from today's)

```
talktual/
├─ engine/                      # today's communication-engine/ workspace (renamed later, history kept)
│  ├─ crates/ce-*               # existing 15 crates, extended
│  └─ adapters/                 # own-model adapters: asr-sherpa, asr-gpu, lid, nmt, llm, tts, ocr
├─ services/                    # Rust workspace: deployable services
│  ├─ edge-gateway/  media-edge/  conversation/  identity/  voice-profile/
│  ├─ org-admin/  billing/  public-api/  telephony/  pack-builder/  quality/  model-registry/
│  └─ shared/ (config, telemetry, auth, grpc protos, testkit)
├─ inference/                   # pools: batchers, model servers, benchmarks (Rust; sidecars where ADR-0046 says)
├─ core/                        # talktual-core: shared client Rust crate (UniFFI + wasm)
├─ apps/
│  ├─ web/                      # today's src/ React app
│  ├─ ios/  android/  desktop/
├─ proto/                       # protocol v2, gRPC, public API schemas
├─ infra/                       # Kubernetes manifests (Helm/Kustomize), Terraform/OpenTofu, dashboards, alerts
├─ eval/                        # evaluation sets (licensed), scripts, reports
└─ docs/                        # ADRs (continue at 0042), runbooks, this plan
```

Migration is incremental: directories move only when their contents are
being worked on; every move keeps history (`git mv`) and CI green.

## 2. Engineering standards

- **Rust:** stable toolchain pinned (`rust-toolchain.toml`), edition 2024,
  `clippy -D warnings`, `rustfmt`, `unsafe_code = "forbid"` outside audited
  FFI crates, `cargo deny` (licences, advisories, bans, sources), no panics
  on the realtime path (errors are typed), bounded queues everywhere.
- **APIs:** every service boundary is a protobuf schema reviewed like code;
  breaking changes need a new version.
- **ADRs:** every significant decision (new dependency, model, protocol,
  trust boundary, data store) gets an ADR, continuing the engine's
  numbering (next: 0042).
- **Code review:** two approvals for realtime-path and security-relevant
  changes; one for the rest.
- **Docs next to code:** each service has a README (purpose, API, limits,
  runbook link).
- **Feature flags:** every user-visible change ships behind a flag
  (server-side evaluation, per region/cohort), removed within 90 days.

## 3. Testing (pyramid)

| Level | What | Tools |
|---|---|---|
| Unit | pure logic, every layer | `cargo test`, vitest (web) |
| Property-based | protection/restoration, revision ordering, protocol codecs, DSP invariants | proptest |
| Concurrency | actor and queue logic | loom (model checking), tokio test utilities |
| Fuzz | every network parser, audio frame handling | cargo-fuzz (continuous, nightly) |
| Contract | service ↔ service, client ↔ server (protocol v2), public API | schema compatibility checks in CI |
| Integration | services with real Postgres/Valkey/NATS | testcontainers |
| Engine scripted | full pipeline with scripted adapters, deterministic timing | ce-testkit (exists) |
| Browser e2e | the web app end to end with stubbed models | Playwright suites (exist; extended) |
| Mobile e2e | iOS/Android flows | XCUITest, Espresso |
| Model quality | per language, per layer | the quality service (§6) |
| Latency regression | per-layer budgets with scripted adapters; end-to-end with real models nightly | CI job + nightly GPU runner |
| Load | 1×, 2×, 5× peak, per cell | goose (Rust) |
| Soak | 24–72 h at realistic load, memory and handle leaks | nightly/weekly |
| Chaos | pod/node/zone loss, network partitions, GPU pool exhaustion | Chaos Mesh (Apache-2.0) in staging |
| Security | SAST (clippy lints, semgrep), dependency audit, DAST on staging, pen tests | CI + external |

Rule kept from the engine: **no sleeps or timing guesses as a test
mechanism**; tests wait on events.

## 4. CI/CD

- GitHub Actions (exists): per-workspace jobs (engine gates, bridge, web —
  all green today), extended per service; caches; required checks on main.
- Build once, promote the same signed image through environments.
- Environments: dev (per-PR preview where cheap) → staging (production-like,
  one cell) → production (cells).
- **Progressive delivery:** canary per cell (1 % → 10 % → 50 % → 100 %) with
  automatic rollback on SLO burn; models and locale packs use the same
  mechanism ([04 §9](04-models.md)).
- Database migrations: expand/contract, backwards compatible, applied
  before the code that needs them.
- Mobile releases: weekly trains, phased store rollout, remote feature flags
  to disable a broken feature without a store release.

## 5. Observability

- **Tracing:** `tracing` + OpenTelemetry across every service; one trace per
  segment through L1–L8 (no content, ids and timings only).
- **Metrics:** RED (rate, errors, duration) per endpoint; USE (utilisation,
  saturation, errors) per pool; business metrics: conversations, spoken
  minutes, cost per minute, languages, step-down rate, "check this" rate.
- **Logs:** structured JSON via Vector; a log schema test forbids content
  fields (audio, text) in any log.
- **Storage:** VictoriaMetrics or Prometheus (metrics), ClickHouse (logs and
  traces at scale), dashboards in Grafana (internal) or a managed service
  (D-24).
- **SLOs with error budgets** (per region, per product):

| SLO | Target |
|---|---|
| Conversation join success | 99.9 % |
| First translated audio p95 (Talk) | ≤ 1.6 s |
| Sentences delivered without step-down | ≥ 99 % |
| Protected items preserved | 100 % (hard; any miss pages on-call) |
| API availability | 99.9 % / 99.95 % enterprise |

## 6. Quality programme (makes O-16 measurable)

- **Evaluation sets per language pair:** everyday dialogue by situation
  (shop, taxi, doctor, hotel, office, friends), numbers/prices/addresses,
  idioms and slang per locale, politeness, noisy audio, accents. Built from
  licensed sources (FLORES-200, CC-BY-SA, for general text) plus our own
  commissioned recordings and dialogues (commercial rights).
- **Metrics:** WER (recognition), LID accuracy, chrF and COMET
  (commercially usable checkpoint) for translation, protected-item
  preservation (hard 100 %), MOS for voices, latency.
- **Human review:** native editors score samples weekly (MQM framework:
  accuracy, fluency, terminology, style, locale convention).
- **Gates:** a model, locale pack or router change ships only if it is no
  worse on any Tier 1 pair beyond a set tolerance and better on its target.
- **Feedback loop:** opt-in corrections and ratings from users feed the
  review queue; never used for training without the opt-in.
- **Provider baseline:** until each own layer passes, the provider it
  replaces is evaluated on the same sets; removal happens only after a win.

## 7. Operations

- **On-call:** follow-the-sun once business customers rely on the service;
  until then, business-hours plus severity-1 paging.
- **Incident process:** severity levels, incident commander, status page
  updates, blameless post-mortems with tracked actions.
- **Runbooks:** one per alert; linked from the alert.
- **Capacity reviews:** monthly per region; cost per minute per pool.
- **Backups and disaster recovery:** PostgreSQL point-in-time recovery;
  cross-region backup copies; recovery drills quarterly. Targets: RPO ≤ 5
  min, RTO ≤ 1 h for the control plane; realtime plane recovers by
  re-routing to another cell/region.
- **Change management:** production changes only through CI/CD; manual
  access audited.

## 8. Documentation

- User help centre in every supported language.
- Developer docs (API, SDKs, guides) generated from schemas plus written
  guides.
- Internal: architecture (this plan), ADRs, runbooks, onboarding guide.

## 9. Team (suggested shape; decision D-20)

| Team | Focus | Size (start → scale) |
|---|---|---|
| Realtime & engine | media edge, conversation service, engine layers, latency | 3 → 8 |
| Speech & language models | recognition, LID, translation, voices, evaluation, distillation | 3 → 8 |
| Clients | Rust core, web, iOS, Android | 3 → 9 |
| Platform & SRE | infrastructure, CI/CD, observability, security, cost | 2 → 6 |
| Business platform | API, SDKs, Live, telephony, meetings, admin, billing | 2 → 8 |
| Product & design | UX, research, accessibility, localisation | 2 → 5 |
| Language quality | native editors and reviewers (contractors per language) | part-time per language |
| Security & privacy | DPO (can be external), security lead | 1 → 3 |

Smallest viable start: about 10–12 engineers plus design and contracted
native reviewers, building stages S0–S3 of the roadmap.
