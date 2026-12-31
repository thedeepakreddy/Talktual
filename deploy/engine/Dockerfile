# Talktual server + Communication Engine bridge, one service.
# Build from the repository root:
#   docker build -f deploy/engine/Dockerfile -t talktual-engine .
# The speech model and native libraries come from the project's own
# checksum-verified fetch script (ADR-0023); no key is baked in.

FROM rust:1-bookworm AS bridge
# communication-engine/rust-toolchain.toml pins the toolchain; rustup installs it.
WORKDIR /src
COPY communication-engine communication-engine
RUN communication-engine/adapters/ce-asr-sherpa/scripts/fetch-model.sh /models
RUN cd communication-engine/adapters/talktual-bridge \
 && SHERPA_ONNX_ARCHIVE_DIR=/models/native cargo build --release --locked --bin talktual-bridge \
 && install -D target/release/talktual-bridge /out/talktual-bridge

FROM node:20-bookworm-slim
ENV NODE_ENV=production
WORKDIR /app
COPY signaling-server/package.json signaling-server/package-lock.json signaling-server/
RUN cd signaling-server && npm ci --omit=dev
COPY signaling-server signaling-server
COPY --from=bridge /out/talktual-bridge bin/talktual-bridge
COPY --from=bridge /models/sherpa-onnx-streaming-zipformer-en-2023-06-26 models/sherpa-onnx-streaming-zipformer-en-2023-06-26
COPY deploy/engine/start.sh bin/start.sh
ENV CE_SHERPA_MODEL_DIR=/app/models/sherpa-onnx-streaming-zipformer-en-2023-06-26
USER node
EXPOSE 8080
CMD ["/app/bin/start.sh"]
