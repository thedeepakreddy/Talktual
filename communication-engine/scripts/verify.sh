#!/usr/bin/env bash
# Verification gates for the Communication Engine workspace (Phases 1-14).
# Usage: scripts/verify.sh            (from anywhere)
#        CE_SKIP_DENY=1 scripts/verify.sh   (skip cargo-deny if not installed)
set -euo pipefail
cd "$(dirname "$0")/.."

step() { printf '\n==> %s\n' "$*"; }

step "rustc / cargo"
rustc --version && cargo --version

step "format"
cargo fmt --all -- --check

step "clippy (all targets, all features, warnings denied)"
cargo clippy --workspace --all-targets --all-features -- -D warnings

step "tests (all targets, default features)"
cargo test --workspace --all-targets

step "tests (all features, including doctests and the cpal adapter on ALSA's null device)"
# On Linux the cpal feature needs the ALSA development package (libasound2-dev).
cargo test --workspace --all-features

step "documentation (warnings denied)"
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --all-features

step "smoke examples"
cargo run -p communication-engine --example runtime_smoke
cargo run -p communication-engine --example audio_smoke
cargo run -p communication-engine --example analysis_smoke
cargo run -p communication-engine --example speech_smoke

step "audio intelligence: optimized replay, regression gate and stress"
cargo test --release -p ce-audio-intel --test pipeline
cargo run --release -p ce-audio-intel --example evaluate -- test

step "speech: optimized replay, held-out regression gate and evaluation tables"
cargo test --release -p ce-speech --test evaluation
cargo run --release -p ce-speech --example evaluate_speech -- robustness

step "semantics: replay regression gate (pinned scores) and evaluation report"
cargo test --release -p ce-semantic --test evaluation
cargo run --release -p ce-semantic --example evaluate_semantic -- all

step "translation: pinned evaluation gate and pair-level report"
cargo test --release -p ce-translate --test evaluation
cargo run --release -p ce-translate --example evaluate_translation -- test

step "orchestration: replay (observer rules) and runtime pipelines, optimized; observer overhead"
cargo test --release -p ce-orchestrate
cargo test --release -p communication-engine --test orchestration_runtime
cargo run --release -p ce-orchestrate --example observer_overhead

step "voice (Phase 8.2-8.8): DSP analysis, representation integrity and compatibility, comparison contract, lifecycle comparison, characterization, lifecycle policy/grant/enrollment/profile/erasure tests, serde round trips and the pinned synthetic evaluation gate (release); synthetic measurements and evaluation report"
cargo test --release -p ce-voice
cargo run --release -p ce-voice --example voice_bench > /dev/null
cargo run --release -p ce-voice --example lifecycle_bench > /dev/null
cargo run --release -p ce-voice --example evaluate_voice > /dev/null

step "speech delivery (Phase 9): contracts, controller (deterministic), output threads, Phase 8 voice-use bridge and engine integration, optimized; synthetic measurements"
cargo test --release -p ce-core --test delivery_contracts
cargo test --release -p ce-delivery
cargo test --release -p ce-voice --test lifecycle_voice_use
cargo test --release -p communication-engine --test speech_delivery
cargo run --release -p ce-delivery --example delivery_bench > /dev/null

step "conversation (Phase 10): contracts, assembler (floor, overlaps, corrections, order-independence property, bounds), evaluation and engine integration, optimized; synthetic evaluation"
cargo test --release -p ce-conversation
cargo test --release -p communication-engine --test conversation_runtime
cargo run --release -p ce-conversation --example evaluate_conversation > /dev/null

step "memory, REWIND and sync (Phase 11): contracts, gate, ordering, revision chains, REWIND, capacity, expiry, integrity, faulty stores, erasure, rebuild and engine integration, optimized; synthetic measurement"
cargo test --release -p ce-memory
cargo test --release -p communication-engine --test memory_runtime
cargo run --release -p ce-memory --example memory_bench > /dev/null
step "routing (Phase 12): policy, router (determinism property), governor, circuits, retry budget and engine integration (scripted adapters), optimized"
cargo test --release -p ce-route
cargo test --release -p communication-engine --test route_runtime

step "modalities (Phase 13): contracts, audio view (derived permission, scoped devices, hot-plug), visual frames, OCR linkage, captions, health isolation and engine integration (fake audio, scripted ASR), optimized"
cargo test --release -p ce-modality
cargo test --release -p communication-engine --test modality_runtime

step "public API (Phase 14): contract catalog, errors, credentials (test-only digest), streams (credit, resume, gaps, redaction), metering, quotas, audit, and the gateway through a real engine (isolation, idempotency, revocation, concurrency), optimized"
cargo test --release -p ce-api

step "cross-target check (compile only; targets installed via rustup only)"
for target in aarch64-apple-ios aarch64-linux-android x86_64-pc-windows-msvc aarch64-apple-darwin; do
  if rustup target list --installed 2>/dev/null | grep -qx "$target"; then
    cargo check -p ce-core -p ce-audio -p ce-audio-intel -p ce-speech -p ce-semantic -p ce-translate -p ce-orchestrate -p ce-voice -p ce-delivery -p ce-conversation -p ce-memory -p ce-route -p ce-modality -p communication-engine -p ce-api --all-features --target "$target"
  else
    echo "skip $target (not installed: rustup target add $target)"
  fi
done
if rustup target list --installed 2>/dev/null | grep -qx wasm32-unknown-unknown; then
  cargo check -p ce-core -p ce-audio -p ce-audio-intel -p ce-speech -p ce-semantic -p ce-translate -p ce-orchestrate -p ce-voice -p ce-delivery -p ce-conversation -p ce-memory -p ce-route -p ce-modality --target wasm32-unknown-unknown
fi

if [[ "${CE_SKIP_DENY:-0}" != "1" ]]; then
  step "dependency licenses, bans, sources and advisories"
  cargo deny check
fi

step "all gates passed"
