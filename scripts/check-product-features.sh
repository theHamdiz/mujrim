#!/usr/bin/env bash
# Runs clippy on what the check of the workspace does not see: every set of features that a release
# or a build variant uses, tuning builds, and the code for other processors. Warnings are errors.
#
# Usage: scripts/check-product-features.sh [--processors]
#   --processors   also every level of Intel and AMD processors, and ARM where its target is there
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."
check() {
  printf '==> %s\n' "$*"
  cargo clippy --quiet "$@"
}

check -p mujrim --all-targets --no-default-features
check -p mujrim-benchmarker --all-targets --no-default-features
for engine in reckless viridithas stockfish obsidian plentychess; do
  check -p "mujrim-${engine}" --features embedded-network
done

for engine in reckless akimbo viridithas ateed hce; do
  check -p "mujrim-${engine}" --all-targets --features tune
done
check -p mujrim-ateed --all-targets --features embedded-network

[[ "${1:-}" == --processors ]] || exit 0
engines=()
for engine in types position syzygy adapter akimbo ateed hce reckless viridithas stockfish obsidian \
  plentychess; do
  engines+=(-p "mujrim-${engine}")
done
# Other flags for the compiler would throw away the builds of every crate.
export CARGO_TARGET_DIR=target/check-processors
if [[ "$(uname -m)" == x86_64 ]]; then
  # With a target named, the flags stay away from build scripts, which run on this computer.
  host="$(rustc -vV | sed -n 's/^host: //p')"
  for level in x86-64-v3 x86-64-v4 native; do
    RUSTFLAGS="-Ctarget-cpu=${level}" check "${engines[@]}" --all-targets --target "${host}"
  done
fi
if rustup target list --installed | grep -qx aarch64-unknown-linux-gnu; then
  for feature in neon dotprod; do
    RUSTFLAGS="-Ctarget-feature=+${feature}" check "${engines[@]}" --target aarch64-unknown-linux-gnu
  done
fi
