#!/usr/bin/env bash
# Release-candidate identity (Phase 15, CE-P15-R001): the commit, whether the
# tree is clean, toolchains, lockfile and gate digests, build settings and
# the bridge's configuration fingerprint. Prints Markdown. It reads files
# and runs local tools only (no network); it builds the scripted bridge
# example if it is missing, to read the bridge's effective settings.
#
# Usage: communication-engine/scripts/candidate-identity.sh   (from anywhere)
set -euo pipefail
cd "$(dirname "$0")/../.."
ce=communication-engine
bridge=$ce/adapters/talktual-bridge

sha() { sha256sum "$1" | cut -d' ' -f1; }
row() { printf '| %s | %s |\n' "$1" "$2"; }

dirty=$(git status --porcelain | wc -l | tr -d ' ')
if [ "$dirty" = 0 ]; then tree=clean; else tree="$dirty uncommitted change(s): not a candidate"; fi

example=$bridge/target/debug/examples/scripted_bridge
if [ ! -x "$example" ]; then
  (cd "$bridge" && cargo build --quiet --example scripted_bridge)
fi
config=$("$example" --print-config)

echo '| Item | Value |'
echo '|---|---|'
row 'Commit' "\`$(git rev-parse HEAD)\`"
row 'Working tree' "$tree"
row 'Rust (workspace)' "$(cd "$ce" && rustc --version) / $(cd "$ce" && cargo --version)"
row 'Pinned toolchain' "\`$ce/rust-toolchain.toml\` channel $(sed -n 's/^channel = "\(.*\)"/\1/p' "$ce/rust-toolchain.toml")"
row 'MSRV (workspace / bridge)' "$(sed -n 's/^rust-version = "\(.*\)"/\1/p' "$ce/Cargo.toml") / $(sed -n 's/^rust-version = "\(.*\)"/\1/p' "$bridge/Cargo.toml")"
row 'Node / npm' "$(node --version) / $(npm --version)"
for f in "$ce/Cargo.lock" "$bridge/Cargo.lock" "$ce/adapters/ce-asr-sherpa/Cargo.lock" package-lock.json signaling-server/package-lock.json "$ce/deny.toml" "$ce/scripts/verify.sh"; do
  row "SHA-256 \`$f\`" "\`$(sha "$f")\`"
done
row 'Build profiles' "workspace \`[profile.dev] debug = 1\` (line $(grep -n '^\[profile.dev\]' "$ce/Cargo.toml" | cut -d: -f1) of Cargo.toml); release: Cargo defaults; RUSTFLAGS ${RUSTFLAGS:-unset}"
row 'Bridge configuration fingerprint' "\`$(printf '%s' "$config" | sha256sum | cut -d' ' -f1)\` (SHA-256 of \`scripted_bridge --print-config\` without its final newline; the bridge binary prints the same settings with its default origins)"
