#!/usr/bin/env bash
# Runs install.sh in a home of its own with a small release made for it: installing, updating,
# refusing what is damaged, continuing a download, and taking everything off again.
#
# INSTALL_SHELL names the shell that reads it, as in "busybox sh". With "powershell" install.ps1 is
# tested in its place.
#
# Usage: scripts/test-install.sh
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

fail() { printf 'test-install: %s\n' "$*" >&2; exit 1; }

cargo build -p mujrim-updater -p mujrim-ateed
target="$(rustc -vV | sed -n 's/^host: //p')"
updater="$(cargo metadata --format-version 1 --no-deps | sed 's/.*"target_directory":"\([^"]*\)".*/\1/')/debug/mujrim-updater"
engine="${updater%-updater}-ateed"
ROOT="$(mktemp -d)"
trap 'rm -rf "${ROOT}"' EXIT
releases="${ROOT}/releases"
address="file://${releases}"
exe=""
if [[ "${target}" == *windows* ]]; then
  exe=".exe"
  updater="$(cygpath -u "$(cygpath -m "${updater//\\\\/\/}")")"
  # cygpath may add the ending of a program that it finds.
  updater="${updater%.exe}"
  engine="${updater%-updater}-ateed"
  address="file:///$(cygpath -m "${releases}")"
  APPDATA="$(cygpath -w "${ROOT}")\\roaming"
  LOCALAPPDATA="$(cygpath -w "${ROOT}")\\local"
  export APPDATA LOCALAPPDATA
fi
export HOME="${ROOT}/home with a space" XDG_DATA_HOME="" XDG_CONFIG_HOME="" XDG_CACHE_HOME=""
mkdir -p "${HOME}"
home="${HOME}/Mujrim"
app="${home}/mujrim-hub${exe}"

# A release with the version $1 whose app says $2.
publish() {
  local name="mujrim-v$1-${target}" folder="${releases}/latest/download"
  mkdir -p "${folder}" "${ROOT}/${name}/nnue"
  cp "${updater}${exe}" "${ROOT}/${name}/mujrim-updater${exe}"
  printf '#!/bin/sh\necho "%s $*"\n' "$2" >"${ROOT}/${name}/mujrim-hub${exe}"
  chmod +x "${ROOT}/${name}/mujrim-hub${exe}"
  printf 'network of %s\n' "$1" >"${ROOT}/${name}/nnue/ateed.nnue"
  cp License.md "${ROOT}/${name}/"
  if [[ -n "${exe}" ]]; then
    file="${name}.zip"
    (cd "${ROOT}" && 7z a -bso0 "${folder}/${file}" "${name}")
  else
    file="${name}.tar.gz"
    tar -czf "${folder}/${file}" -C "${ROOT}" "${name}"
  fi
  sum="$({ sha256sum "${folder}/${file}" 2>/dev/null || shasum -a 256 "${folder}/${file}"; } | cut -d ' ' -f 1)"
  {
    printf '%064d  mujrim-ateed-v%s-%s.tar.gz\n' 0 "$1" "${target}"
    printf '%s  %s\n' "${sum}" "${file}"
  } >"${folder}/SHA256SUMS.txt"
}
# The engine alone, as scripts/package-ateed.sh packs it.
publish_engine() {
  local name="mujrim-ateed-v$1-${target}" folder="${releases}/latest/download"
  mkdir -p "${folder}" "${ROOT}/${name}"
  cp "${engine}${exe}" "${ROOT}/${name}/mujrim-ateed${exe}"
  cp License.md "${ROOT}/${name}/"
  if [[ -n "${exe}" ]]; then
    file="${name}.zip"
    (cd "${ROOT}" && 7z a -bso0 "${folder}/${file}" "${name}")
  else
    file="${name}.tar.gz"
    tar -czf "${folder}/${file}" -C "${ROOT}" "${name}"
  fi
  sum="$({ sha256sum "${folder}/${file}" 2>/dev/null || shasum -a 256 "${folder}/${file}"; } | cut -d ' ' -f 1)"
  {
    printf '%064d  mujrim-v%s-%s.tar.gz\n' 0 "$1" "${target}"
    printf '%s  %s\n' "${sum}" "${file}"
  } >"${folder}/SHA256SUMS.txt"
}
read -ra shell <<<"${INSTALL_SHELL:-sh}"
installer() {
  if [[ "${shell[0]}" != *powershell* && "${shell[0]}" != pwsh ]]; then
    MUJRIM_RELEASES="${address}" "${shell[@]}" ./install.sh --dir "${home}" "$@"
    return
  fi
  local arguments=()
  for argument in "$@"; do
    case "${argument}" in
      --version) arguments+=(-Version) ;;
      --uninstall) arguments+=(-Uninstall) ;;
      --all) arguments+=(-All) ;;
      --keep) arguments+=(-Keep) ;;
      --engines) arguments+=(-Engines) ;;
      --engine-only) arguments+=(-EngineOnly) ;;
      *) arguments+=("${argument}") ;;
    esac
  done
  MUJRIM_RELEASES="${address}" "${shell[@]}" -NoProfile -ExecutionPolicy Bypass -File install.ps1 \
    -Dir "$(cygpath -w "${home}")" "${arguments[@]}"
}

# A download of install.ps1 that stops in its last line must not be a command.
[[ "$(tail -n 1 install.ps1)" == '& {'*'}' ]] || fail "install.ps1 can run without its last options"

publish 1.0.0 first
mkdir -p "${home}"
printf 'mine\n' >"${home}/README.md"
if installer --engines none; then fail "it was installed among the files of the person"; fi
[[ "$(ls -A "${home}")" == README.md && ! -e "${home}.download" ]] || fail "the folder of the person was changed"
rm -r "${home}"
mkdir -p "${home}.download"
printf 'mine\n' >"${home}.download/games.pgn"
if installer --engines none; then fail "it was downloaded to a folder of the person"; fi
if installer --version 7.7.7; then fail "a release that does not exist was installed"; fi
[[ "$(ls -A "${home}.download")" == games.pgn && ! -e "${home}" ]] || fail "a folder of the person was changed"
rm -r "${home}.download"
installer --engines none
grep -q first "${app}" || fail "the app is not there"
if [[ -z "${exe}" ]]; then
  [[ "$("${HOME}/.local/bin/mujrim-hub" one two)" == "first one two" ]] || fail "the command does not start the app"
fi
if [[ "${target}" == *linux* ]]; then
  grep -q "${home}/mujrim-hub" "${HOME}/.local/share/applications/mujrim.desktop" || fail "the app is not in the menu"
fi
if [[ -n "${exe}" ]]; then
  link="${ROOT}/roaming/Microsoft/Windows/Start Menu/Programs/Mujrim Hub.lnk"
  listed='HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\Mujrim'
  [[ -f "${link}" ]] || fail "the app is not in the menu"
  MSYS2_ARG_CONV_EXCL='*' reg query "${listed}" /v UninstallString || fail "the app is not in the list of Windows"
fi
# What the app writes on each system.
case "${target}" in
  *windows*) games="${ROOT}/local/Mujrim" settings="${ROOT}/roaming/mujrim" ;;
  *apple*) games="${HOME}/Library/Application Support/Mujrim" settings="${games}" ;;
  *) games="${HOME}/.local/share/Mujrim" settings="${HOME}/.config/mujrim" ;;
esac
mkdir -p "${games}" "${settings}" "${HOME}/.cache/mujrim"
printf 'game\n' >"${games}/game"

printf 'mine\n' >"${home}/nnue/own.nnue"
publish 1.1.0 second
# The first half of the file, as a download leaves it that was stopped.
mkdir -p "${home}.download"
touch "${home}.download/.mujrim-download"
part="${sum}"
[[ "${shell[0]}" != *powershell* && "${shell[0]}" != pwsh ]] || part+=".zip"
head -c 100000 "${releases}/latest/download/${file}" >"${home}.download/${part}"
installer --engines none
grep -q second "${app}" || fail "the app was not updated"
[[ -f "${home}/nnue/own.nnue" ]] || fail "a file of the person is gone"
[[ ! -e "${home}.download" ]] || fail "the download was left behind"

if installer --engines "deep blue"; then fail "an engine that does not exist was installed"; fi
grep -q second "${app}" || fail "a wrong name of an engine did harm"
if installer --uninstall --engines all; then fail "--engines means nothing with --uninstall"; fi

publish 1.2.0 third
printf 'damage' >>"${releases}/latest/download/${file}"
if installer --engines none; then fail "a damaged release was installed"; fi
grep -q second "${app}" || fail "a damaged release did harm"
if installer --version 7.7.7; then fail "a release that does not exist was installed"; fi
if installer --engine-only; then fail "the engine alone was put into an installed Mujrim"; fi
if installer --engine-only --uninstall; then fail "an engine of an installed Mujrim was removed"; fi

if installer --keep; then fail "--keep means nothing without --uninstall"; fi
installer --uninstall --keep
[[ ! -e "${app}" && -f "${home}/nnue/own.nnue" ]] || fail "uninstalling took the wrong files"
if [[ -z "${exe}" ]]; then
  [[ -z "$(ls "${HOME}/.local/bin")" ]] || fail "commands were left behind"
  [[ ! -e "${HOME}/.cache/mujrim" ]] || fail "the cache was left behind"
else
  [[ ! -e "${link}" ]] || fail "the app is still in the menu"
  if MSYS2_ARG_CONV_EXCL='*' reg query "${listed}"; then fail "Windows still lists the app"; fi
fi
[[ ! -e "${HOME}/.local/share/applications/mujrim.desktop" ]] || fail "the app is still in the menu"
[[ -f "${games}/game" ]] || fail "the games are gone"

publish 1.3.0 fourth
installer --engines none
installer --uninstall --all
for left in "${home}" "${games}" "${settings}"; do
  [[ ! -e "${left}" ]] || fail "${left} was left behind"
done
publish_engine 1.4.0
installer --engine-only
alone="${home}/mujrim-ateed${exe}"
[[ "$(find "${home}" -type f)" == "${alone}" ]] || fail "more than the engine was installed"
[[ -z "$(ls "${HOME}/.local/bin" 2>/dev/null)" ]] || fail "the engine alone needs no commands"
# An engine without its network says so, and in the way of UCI.
printf 'uci\nquit\n' | "${alone}" | tr -d '\r' | grep -q '^uciok$' || fail "the engine does not answer"
installer --engine-only
if installer --engine-only --engines all; then fail "--engines means nothing with --engine-only"; fi
installer --engine-only --uninstall
[[ ! -e "${alone}" ]] || fail "the engine was left behind"
if [[ -z "${exe}" ]]; then
  ln -s "${updater}" "${alone}"
  if installer --engine-only; then fail "a command of an installed Mujrim was replaced"; fi
  rm "${alone}"
  printf '#!/bin/sh\n# Starts Mujrim. Written by mujrim-updater.\nexec true\n' >"${alone}"
  if installer --engine-only; then fail "a command of an installed Mujrim was replaced"; fi
  if installer --engine-only --uninstall; then fail "a command of an installed Mujrim was removed"; fi
  grep -q 'Written by' "${alone}" || fail "a command of an installed Mujrim is gone"
fi
printf 'The installer works in %s\n' "${shell[*]}"
