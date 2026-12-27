# The Engine Lab and the engine in one service, for testing without a
# computer (README, "Test from a phone"). Build it from the repository root:
#   docker build -f communication-engine/adapters/talktual-bridge/Dockerfile .

# The recognition model and the sherpa-onnx libraries (about 350 MB), checked
# against the recorded checksums.
FROM rust:1.97.0-bookworm AS model
COPY communication-engine/adapters/ce-asr-sherpa/scripts/fetch-model.sh /
RUN bash /fetch-model.sh /models

FROM node:22-bookworm-slim AS web
WORKDIR /app
COPY package.json package-lock.json ./
RUN npm ci
COPY index.html vite.config.ts tsconfig.json ./
COPY public public
COPY src src
# The page talks to the engine it came from. The rest of Talktual keeps the
# browser's recognizer.
RUN VITE_CE_BRIDGE_URL=same-origin npm run build

FROM rust:1.97.0-bookworm AS engine
WORKDIR /ce
COPY communication-engine .
COPY --from=model /models/native /native
# The image's own toolchain is the pinned one; do not fetch extra components.
ENV RUSTUP_TOOLCHAIN=1.97.0 SHERPA_ONNX_ARCHIVE_DIR=/native
RUN cd adapters/talktual-bridge && cargo build --release --locked

FROM debian:bookworm-slim
COPY --from=model /models/sherpa-onnx-streaming-zipformer-en-2023-06-26 /model
COPY --from=web /app/dist /site
COPY --from=engine /ce/adapters/talktual-bridge/target/release/talktual-bridge /usr/local/bin/
ENV CE_SHERPA_MODEL_DIR=/model
USER nobody
STOPSIGNAL SIGINT
# Render gives the port and the public address.
CMD ["sh", "-c", "exec talktual-bridge --listen 0.0.0.0:${PORT:-10000} --site /site ${RENDER_EXTERNAL_URL:+--allow-origin $RENDER_EXTERNAL_URL}"]
