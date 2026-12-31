#!/usr/bin/env bash
# Runs the Talktual server and the Communication Engine bridge side by side.
# The bridge listens on loopback only; browsers reach it through the server
# at /engine. If either process stops, the container stops (the platform
# restarts it), so the two never run half-connected.
set -euo pipefail

PORT="${PORT:-8080}"
BRIDGE_PORT="${ENGINE_BRIDGE_PORT:-8091}"
export ENGINE_BRIDGE="127.0.0.1:${BRIDGE_PORT}"

args=(--listen "127.0.0.1:${BRIDGE_PORT}" --services "http://127.0.0.1:${PORT}" --trust-proxy)
# The browser origins the server allows are the ones the bridge allows.
IFS=',' read -ra origins <<< "${ALLOWED_ORIGINS:-}"
for o in "${origins[@]}"; do
  o="${o// /}"
  [[ -n "$o" ]] && args+=(--allow-origin "$o")
done
# The server does not count the bridge's requests; the bridge counts its clients'.
[[ -n "${RATE_LIMIT_PER_MINUTE:-}" ]] && args+=(--rate-limit-per-minute "$RATE_LIMIT_PER_MINUTE")
# One browser opens at most five engine connections (four language pairs and
# the voice); the default leaves room for a few people behind one address.
args+=(--max-connections-per-client "${ENGINE_MAX_CONNECTIONS_PER_CLIENT:-24}")

"${TALKTUAL_BRIDGE_BIN:-/app/bin/talktual-bridge}" "${args[@]}" &
bridge=$!
node "${TALKTUAL_SERVER:-/app/signaling-server/server.js}" &
server=$!

trap 'kill -TERM "$bridge" "$server" 2>/dev/null || true' TERM INT
# Whichever stops first (`set -e` must not end the script before cleanup).
status=0
wait -n "$bridge" "$server" || status=$?
kill -TERM "$bridge" "$server" 2>/dev/null || true
wait || true
# A clean exit of one process still leaves the service broken.
exit $(( status == 0 ? 1 : status ))
