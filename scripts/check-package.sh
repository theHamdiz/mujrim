#!/usr/bin/env bash
# Starts every program of a package from the folder it lies in: each engine has to find a move with
# the network beside it, Ateed with the one inside it, `mujrim` with an engine that it finds itself,
# and the app has to find every engine.
#
# RUN_WITH names the emulator for programs of another processor.
#
# Usage: [RUN_WITH=<command>] scripts/check-package.sh FOLDER
set -euo pipefail

FOLDER="$(cd "$1" && pwd)"
cd "${FOLDER}"
unset MUJRIM_NNUE MUJRIM_HUB
EXE=""
[[ -f mujrim-hub.exe || -f mujrim-ateed.exe ]] && EXE=".exe"
WINDOW="./mujrim-hub${EXE}"
if [[ -d "Mujrim Hub.app" ]]; then
  cd "Mujrim Hub.app/Contents/Resources"
  WINDOW="../MacOS/mujrim-hub"
fi

fail() { printf 'check-package: %s\n' "$*" >&2; exit 1; }

read -ra run <<<"${RUN_WITH:-}"
engines=0
has() {
  # An emulator has all there is.
  ((${#run[@]} == 0)) || return 0
  case "$(uname -s)" in
    Linux) grep -qw "$1" /proc/cpuinfo ;;
    Darwin) [[ "$1" == avx2 && "$(sysctl -n hw.optional.avx2_0 2>/dev/null)" == 1 ]] ;;
    # Windows does not tell. The portable build, which looks for itself, has run the right one.
    *) return 1 ;;
  esac
}
shopt -s nullglob
programs=(engines/mujrim/bin/*/*)
# A package without the app has its engines at the top.
((${#programs[@]} > 0)) || programs=(mujrim-{v60,ak,viri,sf,obs,plenty,ateed,hce}*)
# Gives a program a position and wants a move from it.
ask() {
  local said
  # Engines answer before they read on, so the end of the input does not cut the search short.
  said="$(printf 'uci\nisready\nposition startpos moves e2e4\ngo depth 6\n' | { cat; sleep 3; } |
    ${run[@]+"${run[@]}"} "./$1" 2>&1)" || fail "$1 failed: ${said}"
  grep -q '^uciok' <<<"${said}" || fail "$1 does not speak UCI: ${said}"
  grep -q '^bestmove [a-h][1-8]' <<<"${said}" || fail "$1 found no move: ${said}"
  printf 'works: %s\n' "${1##*/}"
}
for program in "${programs[@]}"; do
  [[ "${program}" != *macos-* || "${program}" == *"macos-$(uname -m | sed 's/arm64/aarch64/')/"* ]] || continue
  # A build for a better processor than this one is not meant to run here.
  case "${program}" in
    *.avx2*) has avx2 || continue ;;
    *.avx512*) has avx512_vbmi2 || continue ;;
    *.dotprod*) has asimddp || continue ;;
  esac
  ask "${program}"
  engines=$((engines + 1))
done
((engines > 0)) || fail "there are no engines"
[[ -z "$(find . -name 'ateed.nnue*')" ]] || fail "the network of Ateed lies beside it and not in it"

# 32-bit Windows gets the dedicated engines and nothing else.
if [[ -f "mujrim${EXE}" || -f "mujrim-updater${EXE}" || -f "${WINDOW}" ]]; then
  ${run[@]+"${run[@]}"} "./mujrim-updater${EXE}" --version
fi
[[ ! -f "mujrim${EXE}" ]] || ask "mujrim${EXE}"
if [[ ! -f "${WINDOW}" ]]; then
  printf '%d engines work\n' "${engines}"
  exit 0
fi
found="$("${WINDOW}" agent call app.engines.list --input '{}')"
for name in Ateed HCE v60 Akimbo Viridithas Stockfish Obsidian PlentyChess; do
  grep -q "Mujrim ${name}" <<<"${found}" || fail "the app does not find Mujrim ${name}: ${found}"
done
"./mujrim-tooling${EXE}" agent list >/dev/null
printf '%d engines work, and the app finds them\n' "${engines}"
