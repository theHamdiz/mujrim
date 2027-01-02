#!/usr/bin/env bash
# Joins the two packages for macOS into one that runs on Intel and Apple processors. The engines of
# both stay as they are, each in the folder of its processor, and share the networks.
#
# Usage: scripts/package-macos-universal.sh APPLE.tar.gz INTEL.tar.gz NAME
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "${work}"' EXIT
mkdir "${work}/apple" "${work}/intel" "${work}/$3"
tar xzf "$1" -C "${work}/apple" --strip-components 1
tar xzf "$2" -C "${work}/intel" --strip-components 1

cp -R "${work}/apple/." "${work}/$3/"
app="${work}/$3/Mujrim Hub.app/Contents"
intel="${work}/intel/Mujrim Hub.app/Contents"
cp -R "${intel}/Resources/engines/." "${app}/Resources/engines/"
for program in MacOS/mujrim-hub Resources/mujrim{,-updater,-benchmarker,-tooling}; do
  lipo -create "${app}/${program}" "${intel}/${program}" -output "${work}/joined"
  mv "${work}/joined" "${app}/${program}"
done
"${ROOT}/scripts/finish-macos-app.sh" "${work}/$3/Mujrim Hub.app"
"${ROOT}/scripts/check-package.sh" "${work}/$3"
tar czf "$3.tar.gz" -C "${work}" "$3"
