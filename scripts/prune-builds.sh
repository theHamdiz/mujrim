#!/usr/bin/env bash
# Keeps the build folders of every worktree and cargo's cache below a limit.
#
# Folders unused for a day always go. While the rest is too large, incremental
# builds go next, then whole folders, the least recently used first. A folder is left alone while
# cargo holds its lock or a program inside it runs. Two always stay: target/engine-vendor-cache holds
# downloads, and target/tmp is where tests put their files, under the lock of another folder.
#
# Usage: scripts/prune-builds.sh [--limit GB] [--watch SECONDS] [--dry-run]
set -euo pipefail

LIMIT_GB=40
WATCH=0
DRY_RUN=0
while (($#)); do
  case "$1" in
    --limit) LIMIT_GB="$2"; shift 2 ;;
    --watch) WATCH="$2"; shift 2 ;;
    --dry-run) DRY_RUN=1; shift ;;
    *) printf 'unknown argument: %s\n' "$1" >&2; exit 2 ;;
  esac
done
LIMIT_KB=$((LIMIT_GB * 1000 * 1000))
UNUSED_MINUTES="${UNUSED_MINUTES:-1440}"
CARGO_CACHE="${CARGO_HOME:-${HOME}/.cargo}"

cd "$(dirname "${BASH_SOURCE[0]}")/.."

targets() {
  git worktree list --porcelain | sed -n 's/^worktree //p' | while IFS= read -r tree; do
    if [[ -d "${tree}/target" && ! -L "${tree}/target" ]]; then
      printf '%s/target\n' "${tree}"
    fi
  done
}

# Files may vanish while a build runs, which `du` and `find` report as errors.
kilobytes() { { du -skc "$@" 2>/dev/null || true; } | tail -1 | cut -f1; }

total() {
  local folders=()
  mapfile -t folders < <(targets)
  kilobytes "${folders[@]}" "${CARGO_CACHE}/registry" "${CARGO_CACHE}/git"
}

in_use() {
  local lock
  while IFS= read -r lock; do
    flock --nonblock "${lock}" true || return 0
  done < <(find "$1" -maxdepth 3 -name '.cargo*lock' 2>/dev/null)
  { find /proc -maxdepth 2 -name exe -printf '%l\n' 2>/dev/null || true; } |
    grep -F -- "$1/" >/dev/null
}

# Prints "<last use> <folder>", least recently used first.
by_age() {
  local target folder
  targets | while IFS= read -r target; do
    for folder in "${target}"/*/; do
      folder="${folder%/}"
      [[ -d "${folder}" && "${folder##*/}" != @(engine-vendor-cache|tmp) ]] || continue
      printf '%s %s\n' "$({ find "${folder}" -maxdepth 3 -printf '%T@\n' 2>/dev/null || true; } |
        sort -n | tail -1 | cut -d. -f1)" "${folder}"
    done
  done | sort -n
}

# Removes $1 unless the build folder $2 it belongs to is in use.
remove() {
  if in_use "$2"; then
    printf 'in use   %s\n' "$1"
    return
  fi
  printf 'removed  %s (%d MB)\n' "$1" "$(($(kilobytes "$1") / 1000))"
  ((DRY_RUN)) || rm -rf -- "$1"
}

too_large() { (($(total) > LIMIT_KB)); }

prune() {
  local oldest used folder
  oldest=$(($(date +%s) - UNUSED_MINUTES * 60))
  while read -r used folder; do
    if ((used < oldest)); then remove "${folder}" "${folder}"; fi
  done < <(by_age)
  # What rustc keeps between builds is large and cheapest to lose.
  while read -r used folder; do
    [[ -d "${folder}/incremental" ]] || continue
    too_large || break
    remove "${folder}/incremental" "${folder}"
  done < <(by_age)
  while read -r used folder; do
    too_large || break
    remove "${folder}" "${folder}"
  done < <(by_age)
  printf '%s  build folders and cargo cache: %d of %d GB\n' \
    "$(date +%T)" "$(($(total) / 1000000))" "${LIMIT_GB}"
}

prune
while ((WATCH)); do
  sleep "${WATCH}"
  if too_large; then prune; fi
done
