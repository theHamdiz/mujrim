#!/usr/bin/env bash
# Puts the networks that the engines read into a folder, under the names they are published with.
# Ateed has its own in the program.
# Running engines have them mapped, so a file is replaced by another one and never written into.
#
# Usage: scripts/collect-networks.sh FOLDER
set -euo pipefail

FOLDER="$1"
cd "$(dirname "${BASH_SOURCE[0]}")/.."
mkdir -p "${FOLDER}"
place() {
  if ! cmp -s "$1" "${FOLDER}/$2"; then
    cp "$1" "${FOLDER}/.$2.new"
    mv -f "${FOLDER}/.$2.new" "${FOLDER}/$2"
  fi
}
resources="networks"
place "${resources}/reckless_v60.nnue" v60-7f587dfb.nnue
place "${resources}/nn-1a298aa575a0.nnue" nn-1a298aa575a0.nnue
place "${resources}/viri_default.nnue.zst" sandhi-s2-b200.nnue.zst
place "${resources}/net87perm.bin" net87perm.bin
place "${resources}/0178r.bin" 0178r.bin
