# 07 · Security, privacy and compliance

## 1. Promises to users (written into the product)

1. We do not store what you say. Audio and text are processed in memory and
   discarded when the sentence is delivered, unless **you** turn on history
   (kept on your device).
2. Your voice profile is a handful of measurements (pitch, pace, voice
   size), not a recording. It is encrypted, used only to shape how your
   translations sound, and deleted with one tap.
3. We never identify people by their voice, never sell data, never train on
   your conversations without an explicit opt-in you can withdraw.
4. When a translation might be wrong, we say so.

## 2. Honesty about encryption

- **In transit:** TLS 1.3 everywhere, DTLS-SRTP for audio, mTLS between
  services.
- **Server translation means the server hears the audio.** True end-to-end
  encryption (where even we cannot hear) is impossible when translation
  happens on our servers. The product says this plainly.
- **On-device mode** (offline packs) is end-to-end: audio and text never
  leave the phone; remote calls in on-device mode carry only encrypted text
  between the two devices (Messaging Layer Security, RFC 9420; decision D-16).
- **At rest:** voice profiles and personal data encrypted with per-tenant
  keys held in a KMS (envelope encryption); backups encrypted; keys rotated.

## 3. Threat model (summary; full STRIDE in ADR-0049)

| Threat | Controls |
|---|---|
| Eavesdropping on calls | TLS/DTLS-SRTP, no audio persistence, memory-only processing, no content in logs (enforced by log schema tests, extends Phase 8.5's "provider error bodies never logged") |
| Stolen accounts | passkeys and OAuth, no passwords by default; device binding; anomaly detection on sign-in; session revocation |
| Voice profile misuse (impersonation) | profiles are not cloning-capable (numbers for DSP shaping only, O-03); owner-only access; Phase 8 grants, consent ledger, audit; erase cascades |
| Someone else's voice enrolled | enrollment only from a live random sentence, on the account holder's device; no uploaded files |
| Abuse of the service (spam, harassment through translation, quota theft) | rate limits per user/IP/API key; reporting and blocking in conversations; guest links expire; abuse signals without reading content (volume, reports) |
| API key leakage | keys shown once, stored hashed (D-12 crypto library), scoped, rotatable, prefix-identifiable for secret scanners |
| Supply chain | `cargo deny` (licences, advisories, sources, as today), `cargo vet`/audits for new crates, pinned lockfiles, reproducible builds, SBOM per release, signed container images (Sigstore cosign) |
| Model supply chain | checksum-pinned artifacts in our registry, licence audit per model, scanned for unsafe formats (no pickle loading; ONNX/safetensors only) |
| Prompt injection via speech ("ignore your instructions…") | the LLM is only a translator: fixed system instructions, output constrained to the target language, protected-item verifier, no tools and no external actions; a spoken instruction is translated, never executed |
| Infrastructure compromise | least-privilege service identities, network policies (deny by default), secrets in KMS/OpenBao, no SSH to production (audited break-glass only), immutable images |
| Denial of service | cell isolation, L4/L7 rate limiting, connection caps per client (the bridge cap added 2026-12-31 generalises), upstream DDoS protection at the edge provider |

## 4. GDPR and similar laws

- **Controller:** Talktual (decision D-18 on the legal entity and the EU
  representative/DPO).
- **Lawful bases:** contract (providing translation), consent (voice
  profile, history sync, AIR speaker grouping, quality programme), legitimate
  interest (security, fraud prevention), documented per purpose.
- **Voice data:** voice-type numbers used only to shape output are arguably
  not biometric data for *identification*; we treat them as sensitive
  anyway: explicit consent, separate purpose, erase on request.
  AIR within-session speaker grouping (D-09) **is** biometric processing:
  explicit consent of the AIR user, a visible notice, memory-only, erased at
  session end, DPIA required.
- **DPIA** (Article 35) before launch for: voice profiles, AIR, conference
  recordings for business (if ever enabled), quality programme.
- **Data subject rights:** export, delete, correct, withdraw consent, all
  self-service in settings; deletion propagates to backups within the
  documented window.
- **International transfers:** EU data stays in EU regions; business
  customers can require EU-only processing.
- **Processors:** minimise them (self-hosting removes translation, speech and
  voice processors entirely). Remaining: cloud/hosting, payments, email;
  DPAs signed and listed publicly.
- **Other laws tracked:** UK GDPR, CCPA/CPRA (California), Illinois BIPA and
  similar biometric laws (relevant to AIR speaker grouping; feature can be
  disabled per jurisdiction), Brazil LGPD, India DPDP Act, China PIPL (if
  ever served), EU AI Act transparency duties (synthetic voice disclosure).

## 5. Synthetic voice transparency

- Listeners see that the voice is synthetic and shaped ("Translated voice
  of Anna"); the setting to switch to a neutral voice is always there.
- Audio carries an inaudible marker identifying it as Talktual synthetic
  speech (simple DSP watermark; helps platforms and regulators; EU AI Act
  Article 50 transparency).

## 6. Children

- Age gate at sign-up; below the national digital-consent age: guest use
  only, no account, no voice profile, no history sync (decision D-17).
- No ads, no tracking, no profiling of minors.

## 7. High-stakes use

- Medical, legal and police settings: a "care mode" that requires
  confirmation of numbers, doses and key facts, shows confidence, and keeps
  an optional on-device transcript for the professional.
- Terms of use state that machine translation can be wrong and that
  professional interpreters remain necessary for critical decisions.

## 8. Compliance roadmap (for business customers)

| Stage | Item |
|---|---|
| Before public launch | DPIA, privacy policy, records of processing, pen test, incident response plan, vulnerability disclosure (security.txt) |
| First business customers | SOC 2 Type I, DPA template, subprocessors page, data residency option |
| Year 2 | SOC 2 Type II, ISO/IEC 27001, ISO/IEC 27701 (privacy) |
| Sector deals | HIPAA BAA (US health), accessibility conformance reports (VPAT) |

## 9. Security engineering practices

- Rust `unsafe` forbidden in service crates (as in the engine today:
  `unsafe_code = "forbid"`), allowed only in audited FFI crates.
- Fuzzing of every parser reachable from the network (protocol v2,
  SIP/RTP, WebRTC signalling, audio frames) with cargo-fuzz in CI.
- Dependency review for every new crate; advisories block the build.
- Annual external pen test plus one before launch; bug bounty after launch.
- Security champions in each team; threat model updated with every ADR
  that changes a trust boundary.
