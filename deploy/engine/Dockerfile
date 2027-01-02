# Talktual server + Communication Engine bridge, one service.
# Build from the repository root:
#   docker build -f deploy/engine/Dockerfile -t talktual-engine .
# The speech model and native libraries come from the project's own
# checksum-verified fetch script (ADR-0023); no key is baked in.
#
# Talktual's own translation and voice models (lean launch) are off by
# default: they are for testing until L3 and the owner's test (D-26), and
# need about 2 GB of memory. To include them:
#   docker build --build-arg OWN_MODELS=1 -f deploy/engine/Dockerfile .
# Builds on x86-64 and ARM64 (the native libraries are checksum-verified
# for both).

FROM rust:1-bookworm AS bridge
ARG OWN_MODELS=0
# communication-engine/rust-toolchain.toml pins the toolchain; rustup installs it.
WORKDIR /src
COPY communication-engine communication-engine
RUN communication-engine/adapters/ce-asr-sherpa/scripts/fetch-model.sh /models
# Own models: pinned revisions and checksums (fetch-own-models.sh).
RUN mkdir -p /models/own \
 && if [ "$OWN_MODELS" = 1 ]; then communication-engine/adapters/ce-own-models/scripts/fetch-own-models.sh /models/own; fi
RUN cd communication-engine/adapters/talktual-bridge \
 && SHERPA_ONNX_ARCHIVE_DIR=/models/native cargo build --release --locked --bin talktual-bridge \
 && install -D target/release/talktual-bridge /out/talktual-bridge
# The voices' sherpa-onnx files, written once here (the image is read-only).
RUN if [ "$OWN_MODELS" = 1 ]; then /out/talktual-bridge --own-models /models/own --prepare-own-models; fi

FROM node:20-bookworm-slim
ARG OWN_MODELS=0
ENV NODE_ENV=production
# The own voices' phonemes come from espeak-ng, run as a separate program
# (never linked; decision D-27). Only with the own models.
RUN if [ "$OWN_MODELS" = 1 ]; then \
      apt-get update && apt-get install -y --no-install-recommends espeak-ng \
      && rm -rf /var/lib/apt/lists/*; \
    fi
WORKDIR /app
COPY signaling-server/package.json signaling-server/package-lock.json signaling-server/
RUN cd signaling-server && npm ci --omit=dev
COPY signaling-server signaling-server
COPY --from=bridge /out/talktual-bridge bin/talktual-bridge
COPY --from=bridge /models/sherpa-onnx-streaming-zipformer-en-2023-06-26 models/sherpa-onnx-streaming-zipformer-en-2023-06-26
# Empty unless OWN_MODELS=1; start.sh uses it when it holds a catalogue.
COPY --from=bridge /models/own models/own
COPY deploy/engine/start.sh bin/start.sh
ENV CE_SHERPA_MODEL_DIR=/app/models/sherpa-onnx-streaming-zipformer-en-2023-06-26
USER node
EXPOSE 8080
CMD ["/app/bin/start.sh"]
