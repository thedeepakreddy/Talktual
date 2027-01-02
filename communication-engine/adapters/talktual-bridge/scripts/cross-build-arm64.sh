#!/usr/bin/env bash
# Cross-build the bridge (with the own models and sherpa-onnx) for ARM64
# Linux on an x86-64 Linux machine, e.g. for an ARM server (lean launch L3).
# The Docker image does not need this: built on an ARM machine, it builds
# natively (fetch-model.sh picks the aarch64 archive by `uname -m`).
#
# Needs: gcc-aarch64-linux-gnu g++-aarch64-linux-gnu (apt), the Rust target
# aarch64-unknown-linux-gnu, and the aarch64 sherpa-onnx archive:
#   SHERPA_ARCH=aarch64 ../ce-asr-sherpa/scripts/fetch-model.sh ~/ce-models
# To try the result here: qemu-aarch64 -L /usr/aarch64-linux-gnu BINARY
#
# Usage: scripts/cross-build-arm64.sh   (output: $CARGO_TARGET_DIR, default ~/arm-target)
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc
export CC_aarch64_unknown_linux_gnu=aarch64-linux-gnu-gcc
export CXX_aarch64_unknown_linux_gnu=aarch64-linux-gnu-g++
export AR_aarch64_unknown_linux_gnu=aarch64-linux-gnu-ar
export SHERPA_ONNX_ARCHIVE_DIR="${SHERPA_ONNX_ARCHIVE_DIR:-$HOME/ce-models/native}"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/arm-target}"
cargo build --release --locked --target aarch64-unknown-linux-gnu --bin talktual-bridge
echo "$CARGO_TARGET_DIR/aarch64-unknown-linux-gnu/release/talktual-bridge"
