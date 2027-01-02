#!/usr/bin/env bash
# Builds the app, the engines and the tools for this computer and puts them together in
# dist/<system>-<processor>. Runs on Linux, macOS and Windows (Git Bash).
#
# With --archive NAME it packs a fresh folder as NAME.tar.gz or NAME.zip for a release. Without it
# the files of dist are replaced one by one: dist may hold other engines and networks.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "${ROOT}"
ARCHIVE=""
if [[ "${1:-}" == --archive ]]; then
  ARCHIVE="$2"
fi
HOST="$(rustc -vV | sed -n 's/^host: //p')"
RELEASE="${ROOT}/target/release"
EXE=""
case "${HOST}" in
  *windows*) PLATFORM=windows; EXE=".exe" ;;
  *apple*) PLATFORM=macos ;;
  *) PLATFORM=linux ;;
esac
# The names of the folders that mujrim-protocols looks for.
PLATFORM+="-${HOST%%-*}"
DIST="${ROOT}/dist/${PLATFORM}"
if [[ -n "${ARCHIVE}" ]]; then
  DIST="${ROOT}/target/package/${ARCHIVE}"
  rm -rf "${DIST}"
fi
# A release for macOS is an app, whose programs lie with its resources. Only the one that opens
# the window has its place beside them.
WINDOW="${DIST}"
if [[ -n "${ARCHIVE}" && "${HOST}" == *apple* ]]; then
  APP="${DIST}/Mujrim Hub.app/Contents"
  WINDOW="${APP}/MacOS"
  DIST="${APP}/Resources"
  mkdir -p "${WINDOW}"
fi

log() { printf '==> %s\n' "$*"; }

# The machines of CI begin empty.
[[ -n "${CI:-}" ]] || "${ROOT}/scripts/prune-builds.sh"

log "Building the app and the tools"
tools=(mujrim-hub mujrim mujrim-updater mujrim-benchmarker mujrim-tooling)
packages=()
for tool in "${tools[@]}"; do
  packages+=(-p "${tool}")
done
cargo build --release "${packages[@]}"

# They lie beside the engines once, not in every one of them.
log "Collecting the networks"
scripts/collect-networks.sh "${DIST}/nnue"

log "Building the dedicated engines for each CPU level"
MUJRIM_NNUE="${DIST}/nnue" "${ROOT}/scripts/build-engine-variants.sh" "${RELEASE}"

log "Assembling ${DIST#"${ROOT}/"}"
# Replaces by rename, so that a running program keeps its file. An old copy never stays unnoticed.
install_program() {
  if [[ ! -x "${RELEASE}/$1" ]]; then
    printf 'package: %s was not built\n' "$1" >&2
    exit 1
  fi
  cp "${RELEASE}/$1" "$2/.$1.new"
  mv -f "$2/.$1.new" "$2/$1"
}
for tool in "${tools[@]}"; do
  folder="${DIST}"
  [[ "${tool}" != mujrim-hub ]] || folder="${WINDOW}"
  install_program "${tool}${EXE}" "${folder}"
done

if [[ -z "${ARCHIVE}" ]]; then
  # Our own engines are built anew, and an old copy of one would only hide it.
  for extra in engines/* nnue books; do
    [[ -d "${extra}" && "${extra}" != engines/mujrim ]] || continue
    mkdir -p "${DIST}/${extra}"
    cp -a --remove-destination "${extra}/." "${DIST}/${extra}/"
  done
  # Ateed has its network in the program.
  rm -f "${DIST}"/nnue/ateed.nnue*
fi

ENGINES="${DIST}/engines/mujrim/bin/${PLATFORM}"
mkdir -p "${ENGINES}"
for engine in mujrim-v60 mujrim-ak mujrim-viri mujrim-sf mujrim-obs mujrim-plenty mujrim-ateed mujrim-hce; do
  for level in "" $("${ROOT}/scripts/build-engine-variants.sh" --levels); do
    install_program "${engine}${level:+.${level}}${EXE}" "${ENGINES}"
  done
done
# The app looks beside bin/ first, so an older copy there would win.
for program in "${DIST}"/engines/mujrim/mujrim-*; do
  if [[ -f "${program}" ]]; then
    ln -f "${ENGINES}/${program##*/}" "${program}"
  fi
done

[[ -n "${ARCHIVE}" ]] || exit 0

log "Packing ${ARCHIVE}"
PACKAGE="${ROOT}/target/package/${ARCHIVE}"
cp README.md License.md "${PACKAGE}/"
cp crates/mujrim-syzygy/fathom/LICENSE "${PACKAGE}/LICENSE-FATHOM"
cp crates/mujrim-hub/assets/pieces/ATTRIBUTION.md "${PACKAGE}/PIECE-SETS-ATTRIBUTION.md"
cp crates/mujrim-hub/assets/pieces/LICENSE-LILA.md "${PACKAGE}/"
if [[ -n "${APP:-}" ]]; then
  "${ROOT}/scripts/finish-macos-app.sh" "${PACKAGE}/Mujrim Hub.app"
fi
"${ROOT}/scripts/check-package.sh" "${PACKAGE}"
"${ROOT}/scripts/package-ateed.sh" "${ARCHIVE}"
cd "${ROOT}/target/package"
if [[ -n "${EXE}" ]]; then
  7z a -bso0 "${ARCHIVE}.zip" "${ARCHIVE}"
else
  tar czf "${ARCHIVE}.tar.gz" "${ARCHIVE}"
fi
