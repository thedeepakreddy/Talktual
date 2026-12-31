# ADR: the bridge reaches Talktual's services over loopback HTTP (`ureq`, no TLS)

Status: accepted (owner decision "Use your services", 2026-12-31).

## Context

The engine runs on the server next to the Talktual signaling server. Real
translation and voice already exist there: `POST /api/translate` (Gemini,
DeepL or MyMemory) and `POST /api/tts` (ElevenLabs, raw PCM). Provider keys
must stay in that one process. The engine's adapter traits are synchronous
and run on the engine's own threads (translation worker, synthesis thread),
so a blocking client fits; an async client would need a runtime handle
inside the adapter.

## Decision

* The bridge gets one new dependency, `ureq` 2.12 with **default features
  off** (no TLS, no compression). It was already in the bridge's lock file
  (build dependency of `sherpa-onnx-sys`), so no new crate enters the build.
* The services URL must be `http://host:port` and is meant for the same
  machine (`--services http://127.0.0.1:8080`). No secret crosses it, so
  TLS adds nothing; a remote URL would send user text unencrypted and is
  not supported.
* Both adapters declare `Remote` locality. The engine refuses them unless
  the client set `allow_remote` (translation privacy / speech output) and,
  for speech, the session has `remote_processing` consent. The bridge grants
  that consent only when the client's `start`/`speech-open` asks for it,
  which Talktual does only outside "On-device only" mode.
* Rate limits: the bridge counts paid requests (`text` finals and
  `speech-say`) per client address with the server's budget
  (`--rate-limit-per-minute`, `--trust-proxy`). The server, with
  `ENGINE_BRIDGE=1`, does not count loopback requests that carry no
  `X-Forwarded-For` a second time.

## Consequences

* No API key, model download or new paid service; costs are the existing
  providers'.
* Speech is 24 kHz only (`TTS_SAMPLE_RATE` must stay 24000); CE does not
  resample (D-3). A server answering MP3 (its fallback when an account
  refuses PCM) fails the delivery, and Talktual uses the browser voice.
* Tests use a stub HTTP server on a loopback port; nothing reaches a
  provider (`tests/services.rs`).
