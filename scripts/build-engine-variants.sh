#!/usr/bin/env bash
# Build the dedicated engines for each CPU level and place them in a directory.
# Each portable binary starts the best variant for the host by itself.
#
# A level this machine can run is built twice: the first build records which code
# a benchmark uses, the second is optimized for it. A level it cannot run uses what was
# recorded for the one below, which brings more than half as much. This needs an llvm-profdata
# that understands rustc's profiles; PROFILE=0 skips it. Ateed carries its network, the
# other engines read theirs from files: a level is profiled with those in MUJRIM_NNUE or nnue.
#
# CARGO_BUILD="cargo zigbuild" builds for another system. RUN_WITH says how its programs run here:
# empty for directly, the name of an emulator, or "none".
#
# Usage: [TARGET=<rustc target>] scripts/build-engine-variants.sh [DEST ...]
#        scripts/build-engine-variants.sh --levels    prints the levels besides the portable one
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "${ROOT}"
HOST="$(rustc -vV | sed -n 's/^host: //p')"
TARGET="${TARGET:-${HOST}}"
if [[ "${TARGET}" != "${HOST}" ]]; then
  RUN_WITH="${RUN_WITH-none}"
fi
read -ra run <<<"${RUN_WITH:-}"
# Keep the features in step with variants() in mujrim-adapter's cpu_variant.rs.
case "${TARGET}" in
  x86_64-*) LEVELS=(avx2 avx512) ;;
  # Every Apple processor has the dot products, and rustc uses them for it.
  aarch64-apple-*) LEVELS=() ;;
  aarch64-*) LEVELS=(dotprod) ;;
  *) LEVELS=() ;;
esac
flags_of() {
  case "${TARGET%%-*}-$1" in
    x86_64-portable) printf '%s' "-C target-cpu=x86-64" ;;
    x86_64-avx2) printf '%s' "-C target-cpu=x86-64-v3" ;;
    x86_64-avx512) printf '%s' "-C target-cpu=x86-64-v4 -C target-feature=+avx512vbmi,+avx512vbmi2,+avx512vnni,+avx512bitalg,+avx512vpopcntdq,+gfni" ;;
    aarch64-dotprod) printf '%s' "-C target-feature=+dotprod,+lse" ;;
  esac
}
if [[ "${1:-}" == --levels ]]; then
  printf '%s\n' ${LEVELS[@]+"${LEVELS[@]}"}
  exit 0
fi
EXE=""
[[ "${TARGET}" == *windows* ]] && EXE=".exe"
DESTS=("$@")
if ((${#DESTS[@]} == 0)); then
  DESTS=("${ROOT}/target/release")
fi

[[ -n "${CI:-}" ]] || "${ROOT}/scripts/prune-builds.sh"

PACKAGES=(-p mujrim-reckless -p mujrim-akimbo -p mujrim-viridithas
  -p mujrim-stockfish -p mujrim-obsidian -p mujrim-plentychess -p mujrim-ateed
  -p mujrim-hce)
BINARIES=(mujrim-v60 mujrim-ak mujrim-viri mujrim-sf mujrim-obs mujrim-plenty
  mujrim-ateed mujrim-hce)

read -ra cargo_build <<<"${CARGO_BUILD:-cargo build}"
build() {
  RUSTFLAGS="$2" "${cargo_build[@]}" --release "${PACKAGES[@]}" \
    --features mujrim-ateed/embedded-network \
    --target "${TARGET}" --target-dir "$1"
}

profdata() {
  local tool
  for tool in "$(rustc --print sysroot)/lib/rustlib/${HOST}/bin/llvm-profdata${EXE}" llvm-profdata; do
    if command -v "${tool}" >/dev/null; then
      "${tool}" "$@"
      return
    fi
  done
  return 1
}

# Whether rustc can record profiles for the target, and this machine can run it.
can_record() {
  [[ "${PROFILE:-1}" != 0 && "${RUN_WITH:-}" != none ]] || return 1
  local libraries
  libraries="$(rustc --print sysroot)/lib/rustlib/${TARGET}/lib"
  [[ -z "${EXE}" ]] || libraries="$(cygpath -u "${libraries}")"
  compgen -G "${libraries}/libprofiler_builtins*" >/dev/null
}

# Prints the profile of a level, or nothing when it cannot be recorded here.
record() {
  local directory="target/engines-$1" flags="$2" binary
  local recorded=0
  local root="${ROOT}"
  # rustc on Windows does not know the paths of Git Bash.
  [[ -z "${EXE}" ]] || root="$(cygpath -m "${ROOT}")"
  local raw="${root}/${directory}/profiles" merged="${root}/${directory}/merged.profdata"
  can_record || return 0
  mkdir -p "${raw}"
  find "${raw}" -name '*.profraw' -delete
  build "${directory}-recording" "${flags} -Cprofile-generate=${raw}" >&2
  for binary in "${BINARIES[@]}"; do
    if ${run[@]+"${run[@]}"} "${directory}-recording/${TARGET}/release/${binary}${EXE}" bench >&2; then
      recorded=$((recorded + 1))
    else
      printf 'no profile of %s for %s: it does not run here\n' "${binary}" "$1" >&2
    fi
  done
  ((recorded > 0)) || return 0
  if profdata merge -o "${merged}" "${raw}" >&2; then
    printf '%s' "${merged}"
  else
    printf 'no profile for %s: llvm-profdata is missing or does not fit rustc\n' "$1" >&2
  fi
}

profile=""
for variant in portable ${LEVELS[@]+"${LEVELS[@]}"}; do
  printf '==> %s (%s)\n' "${BINARIES[*]}" "${variant}"
  flags="$(flags_of "${variant}")"
  optimized="${flags}"
  recorded="$(record "${variant}" "${flags}")"
  if [[ -n "${recorded}" ]]; then
    profile="${recorded}"
    optimized+=" -Cprofile-use=${profile}"
  elif [[ -n "${profile}" ]]; then
    # Some functions are written differently for this level, and stay without a profile.
    printf '%s uses the profile of the level below\n' "${variant}"
    optimized+=" -Cprofile-use=${profile} -Cllvm-args=-no-pgo-warn-mismatch"
  fi
  build "target/engines-${variant}" "${optimized}"
  suffix=".${variant}"
  [[ "${variant}" == portable ]] && suffix=""
  for dest in "${DESTS[@]}"; do
    mkdir -p "${dest}"
    for binary in "${BINARIES[@]}"; do
      # Replace by rename so a running engine keeps its file.
      cp "target/engines-${variant}/${TARGET}/release/${binary}${EXE}" "${dest}/.${binary}.new"
      mv -f "${dest}/.${binary}.new" "${dest}/${binary}${suffix}${EXE}"
    done
  done
done
