# 08 · Clients

## 1. Strategy

One **shared Rust core** holds everything that is not UI. Thin native UIs
give the best experience on each platform. The existing React app remains
the web client.

```
                 ┌───────────────────────── talktual-core (Rust) ─────────────────────────┐
                 │ protocol v2 client · session & resume · audio pipeline (VAD, AGC,       │
                 │ endpointing) · voice shaping DSP · device TTS/ASR/OCR/NMT runners       │
                 │ (sherpa-onnx / ONNX Runtime / CTranslate2) · offline packs · protection │
                 │ (numbers, money) · locale formatting · strings catalogue · crypto       │
                 └───────┬──────────────────────────┬──────────────────────────┬──────────┘
                         │ UniFFI (Swift)           │ UniFFI (Kotlin)          │ wasm-bindgen
                 ┌───────▼────────┐        ┌────────▼────────┐        ┌────────▼─────────┐
                 │ iOS app        │        │ Android app     │        │ Web app / PWA    │
                 │ SwiftUI        │        │ Jetpack Compose │        │ React (existing) │
                 │ App Clip       │        │ Instant App     │        │ instant join     │
                 └────────────────┘        └─────────────────┘        └──────────────────┘
```

Why this split (ADR-0050): background audio, lock-screen controls,
Bluetooth earbuds, CallKit/ConnectionService, App Clips and battery
behaviour are best with native UI, while one Rust core avoids writing the
hard parts three times. Alternative considered: Tauri 2 mobile (one React UI
in a native shell, Rust backend): cheaper to build, weaker for background
audio and call integration. Kept as the desktop option.

## 2. Web app (exists; evolves)

- React 19 + Vite, as today. The UI design stays; logic moves to
  `talktual-core` compiled to WebAssembly (audio pipeline in an
  AudioWorklet, DSP voice shaping, protocol client).
- **Instant join:** the link or QR opens a lightweight join page (< 150 KB
  initial download) that asks only for the microphone; the rest loads while
  the person talks.
- Installable PWA; works offline for the phrasebook and installed packs
  (OPFS storage).
- Browser speech recognition is no longer used once own recognition is live
  (it sends audio to the browser vendor; O-01).

## 3. iOS app

- SwiftUI, `talktual-core` as an XCFramework via UniFFI.
- **App Clip** for instant join from QR/NFC/link, no install.
- Background audio session, CallKit for incoming calls, AirPods routing,
  Live Activities for an ongoing conversation.
- On-device: Apple Vision OCR; device TTS and shaping; offline packs;
  Neural Engine use through Core ML where a model is exported (benchmark
  against ONNX Runtime CPU).
- Share extension: translate text or images from other apps.

## 4. Android app

- Jetpack Compose, `talktual-core` as an AAR via UniFFI.
- **Instant App** (or web join) for no-install join.
- Foreground service for ongoing conversations, ConnectionService,
  Bluetooth headset routing.
- ML Kit OCR on device; NNAPI/GPU delegates where they beat CPU.
- Must run on mid-range devices (4 GB RAM, Android 10+); low-end devices
  fall back to server-side synthesis and recognition.

## 5. Desktop (later)

- Tauri 2 (Rust + the React UI) for macOS, Windows, Linux: meetings,
  captions overlay for any app, conference interpreting booths.

## 6. Offline language packs

| Pack content | Size target (per language) |
|---|---|
| Small recognizer | 40–80 MB |
| NMT students to/from English (and top pairs) | 20–40 MB per direction |
| 2–3 base voices | 20–60 MB each |
| Phrasebook, protection rules, locale formatting | < 2 MB |

- Downloaded on Wi-Fi by default; the app suggests packs before a trip
  (user's travel language or the country the phone roams in).
- Quality is lower than online; the app shows "offline quality".
- Built by the pack builder service; versioned and signed; delta updates.

## 7. Device capability tiers

At start-up the core measures the device (CPU class, RAM, accelerators,
battery state) and picks a tier:

| Tier | On device | On server |
|---|---|---|
| High (recent flagship) | VAD, endpointing, voice synthesis + shaping, OCR, optional recognition | recognition (optional), translation |
| Mid | VAD, endpointing, synthesis + shaping, OCR | recognition, translation |
| Low / web on weak devices | VAD | everything else |
| Battery saver | VAD | everything else |

## 8. UX engineering standards

- Cold start to home screen ≤ 1.5 s on mid-range devices.
- Main-thread frame budget kept (no jank while captions stream).
- All strings from the shared catalogue; right-to-left layouts tested.
- Accessibility checks in CI (web: axe, as the existing a11y e2e suite;
  native: XCUITest/Espresso accessibility audits).
- Haptics and sounds consistent across platforms; a sound-off mode.

## 9. Earbuds and hardware

- Any Bluetooth earbuds: the listener's translation plays privately; the
  phone's microphone or the earbud microphone captures speech (the core
  picks the better signal).
- Later (optional): partner hardware (earbuds with an SDK) via the public
  API; no custom hardware in this plan.
