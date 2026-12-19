#!/usr/bin/env bash
# Prune cargo 1.100+ build output, target/<profile>/build/<crate>/<16 hex>/, which
# cargo-sweep 0.8 does not understand. A variant goes when no file in it was modified
# within GC_DAYS (default 14); file times only, as cargo bumps the dir's own mtime.
# Crate dirs this emptied go too. Old-layout build/<crate>-<hash>/ dirs are left to
# cargo-sweep. Each profile is pruned under cargo's own build locks, so a running build
# is skipped, never disturbed. Hygiene: always exits 0. Spec: specs/020-gc-build-dir.
#   scripts/gc-build-dir.sh [--dry-run]
set -u
export LC_ALL=C
days=${GC_DAYS:-14}
dry=${1:-}
target=${CARGO_TARGET_DIR:-target}

prune() { # $1 = profile build dir; runs while holding the profile locks
  local build=$1 freed=0 d crate kb recent
  declare -A emptied=()
  for d in "$build"/*/*/; do
    d=${d%/}
    # Only the new layout: build/<crate>/<16 lower-case hex digits>.
    [[ ${d##*/} =~ ^[0-9a-f]{16}$ ]] || continue
    # Any file touched within the window keeps the variant; so does an unreadable tree.
    recent=$(find "$d" -type f -mtime "-$days" -print -quit 2>/dev/null) || continue
    [[ -z $recent ]] || continue
    kb=$(du -sk "$d" | cut -f1); freed=$((freed + kb))
    crate=${d%/*}; emptied[$crate]=1
    [[ $dry == --dry-run ]] || rm -rf -- "$d"
  done
  (( ${#emptied[@]} )) || return 0
  if [[ $dry == --dry-run ]]; then
    echo "gc: would free $(( (freed + 1023) / 1024 )) MiB in $build"
  else
    for crate in "${!emptied[@]}"; do rmdir -- "$crate" 2>/dev/null; done
    echo "gc: freed $(( (freed + 1023) / 1024 )) MiB in $build"
  fi
  return 0
}
export -f prune; export days dry

[[ $days =~ ^[0-9]+$ ]] || { echo "gc: GC_DAYS=$days is not a whole number of days; build dirs not pruned"; exit 0; }
[[ -d $target ]] || exit 0
command -v flock >/dev/null || { echo "gc: flock not found; build dirs not pruned"; exit 0; }
for build in "$target"/*/build "$target"/*/*/build; do
  [[ -d $build ]] || continue
  # Cargo splits its lock in three; hold every one that exists.
  cmd=(bash -c 'prune "$1"' _ "$build")
  for lock in "${build%/build}"/.cargo-{lock,build-lock,artifact-lock}; do
    [[ -e $lock ]] && cmd=(flock -n "$lock" "${cmd[@]}")
  done
  [[ ${cmd[0]} == flock ]] || continue   # no cargo lock: not a cargo build dir
  "${cmd[@]}" || echo "gc: ${build%/build} is building; build dirs not pruned"
done
exit 0
