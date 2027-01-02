#!/usr/bin/env bash
# Packs Ateed alone, which has its network inside, out of a finished package: for people who have a chess
# program already. It lies beside the package as mujrim-ateed-<version>-<system>.
#
# Usage: scripts/package-ateed.sh PACKAGE    (a folder in target/package)
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "${ROOT}/target/package"
PACKAGE="$1"
NAME="mujrim-ateed-${PACKAGE#mujrim-}"
rm -rf "${NAME}"
mkdir -p "${NAME}"
find "${PACKAGE}" -type f \( -name 'mujrim-ateed' -o -name 'mujrim-ateed.*' \) -exec cp {} "${NAME}/" \;
compgen -G "${NAME}/mujrim-ateed*" >/dev/null || {
  printf 'package-ateed: %s has no Ateed\n' "${PACKAGE}" >&2
  exit 1
}
cp "${ROOT}/License.md" "${NAME}/"
cp "${ROOT}/crates/mujrim-syzygy/fathom/LICENSE" "${NAME}/LICENSE-FATHOM"
if [[ -f "${NAME}/mujrim-ateed.exe" ]]; then
  rm -f "${NAME}.zip"
  7z a -bso0 "${NAME}.zip" "${NAME}"
else
  tar czf "${NAME}.tar.gz" "${NAME}"
fi
