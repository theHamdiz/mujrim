#!/usr/bin/env bash
# Builds the engines and the updater for a system without the app (small boards, phones, Alpine, old
# computers) with cargo-zigbuild, and packs them as NAME.tar.gz or NAME.zip in target/package.
#
# RUN_WITH names the emulator that records their profiles and tries them; RUN_WITH=none leaves
# that out.
#
# Usage: TARGET=<rustc target> [RUN_WITH=<command>] scripts/package-engines.sh NAME
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "${ROOT}"
export RUN_WITH="${RUN_WITH:-}"
export CARGO_BUILD="${CARGO_BUILD:-cargo zigbuild}"
FOLDER="target/package/$1"
rm -rf "${FOLDER}"
mkdir -p "${FOLDER}"

# The encryption that downloads need does not build for 32-bit Windows without an assembler, so
# only the dedicated engines are there for it.
if [[ "${TARGET}" != i686-*windows* ]]; then
  read -ra cargo_build <<<"${CARGO_BUILD}"
  "${cargo_build[@]}" --release --target "${TARGET}" -p mujrim -p mujrim-updater
  cp "target/${TARGET}/release/mujrim" "target/${TARGET}/release/mujrim-updater" "${FOLDER}/"
fi
scripts/collect-networks.sh "${FOLDER}/nnue"
MUJRIM_NNUE="${ROOT}/${FOLDER}/nnue" scripts/build-engine-variants.sh "${FOLDER}"
cp README.md License.md "${FOLDER}/"
cp crates/mujrim-syzygy/fathom/LICENSE "${FOLDER}/LICENSE-FATHOM"
[[ "${RUN_WITH:-}" == none ]] || scripts/check-package.sh "${FOLDER}"
scripts/package-ateed.sh "$1"
cd target/package
if [[ "${TARGET}" == *windows* ]]; then
  rm -f "$1.zip"
  7z a -bso0 "$1.zip" "$1"
else
  tar czf "$1.tar.gz" "$1"
fi
