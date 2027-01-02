#!/usr/bin/env bash
# Builds the documentation of our own crates, private items too. A broken link is an error.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."
cargo doc --quiet --workspace --no-deps --document-private-items \
  --exclude floem_style --exclude floem-vger --exclude floem_vger_renderer
