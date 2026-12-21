#!/usr/bin/env bash
set -euo pipefail

if [ "$(uname -s)" != Linux ]; then
  echo "cargo-target-gc supports Linux only" >&2
  exit 2
fi

MODE=dry-run
RECLAIM_NOW=0
case "${1:-}" in
  "" | --dry-run) ;;
  --apply) MODE=apply ;;
  --reclaim-now)
    MODE=apply
    RECLAIM_NOW=1
    ;;
  -h | --help)
    printf '%s\n' \
      'Usage: cargo-target-gc.sh [--dry-run|--apply|--reclaim-now]' \
      '' \
      'Prunes inactive Hypercolor Cargo profiles only when aggregate target' \
      'usage exceeds the high-water mark. Dry-run is the default.'
    exit 0
    ;;
  *)
    echo "unknown argument: $1" >&2
    exit 2
    ;;
esac

CACHE_ROOT="${HYPERCOLOR_CACHE_DIR:-$HOME/.cache/hypercolor}"
HIGH_WATER="${HYPERCOLOR_GC_HIGH_WATER_BYTES:-$((300 * 1024 * 1024 * 1024))}"
LOW_WATER="${HYPERCOLOR_GC_LOW_WATER_BYTES:-$((240 * 1024 * 1024 * 1024))}"
MIN_AGE_DAYS="${HYPERCOLOR_GC_MIN_AGE_DAYS:-14}"
RECLAIM_MIN_AGE_SECONDS="${HYPERCOLOR_GC_RECLAIM_MIN_AGE_SECONDS:-900}"

for value in "$HIGH_WATER" "$LOW_WATER" "$MIN_AGE_DAYS" "$RECLAIM_MIN_AGE_SECONDS"; do
  [[ "$value" =~ ^[0-9]+$ ]] || {
    echo "GC thresholds must be non-negative integers" >&2
    exit 2
  }
done
if [ "$LOW_WATER" -ge "$HIGH_WATER" ]; then
  echo "low-water bytes must be smaller than high-water bytes" >&2
  exit 2
fi

mkdir -p "$CACHE_ROOT"
exec 8>"$CACHE_ROOT/target-gc.lock"
if ! flock -n 8; then
  echo "[cargo-gc] another collection is already running"
  exit 0
fi

TARGET_ROOTS=()
TARGET_OWNERS=()

add_target_root() {
  local path="$1"
  local owner="$2"
  [ -d "$path" ] || return 0

  local canonical existing
  canonical="$(cd "$path" && pwd -P)"
  case "$canonical" in
    / | /home | /tmp | /usr | /var | "$HOME" | "$HOME/dev")
      echo "[cargo-gc] refusing broad target root: $canonical" >&2
      return 0
      ;;
  esac
  for existing in "${!TARGET_ROOTS[@]}"; do
    if [ "${TARGET_ROOTS[existing]}" = "$canonical" ]; then
      return 0
    fi
  done
  TARGET_ROOTS+=("$canonical")
  TARGET_OWNERS+=("$owner")
}

register_worktree() {
  local worktree="$1"
  [ -d "$worktree" ] || return 0
  add_target_root "$worktree/target" "$worktree"
  add_target_root "$worktree/crates/hypercolor-ui/target" "$worktree"
  add_target_root "$worktree/crates/hypercolor-internal-ui/target" "$worktree"
  if [ -d "$worktree/oss" ] && [ ! -L "$worktree/oss" ]; then
    add_target_root "$worktree/oss/crates/hypercolor-ui/target" "$worktree"
  fi
}

if [ "${HYPERCOLOR_GC_REPOS+x}" = x ]; then
  repo_list="$HYPERCOLOR_GC_REPOS"
else
  repo_list="$HOME/dev/hypercolor:$HOME/dev/hypercolor.lighting"
fi
while IFS= read -r repo; do
  [ -e "$repo/.git" ] || continue
  while IFS= read -r worktree; do
    register_worktree "$worktree"
  done < <(git -C "$repo" worktree list --porcelain | sed -n 's/^worktree //p')
done < <(printf '%s\n' "$repo_list" | tr ':' '\n')

if [ "${HYPERCOLOR_GC_TARGETS+x}" = x ]; then
  while IFS= read -r target; do
    [ -z "$target" ] || add_target_root "$target" ""
  done < <(printf '%s\n' "$HYPERCOLOR_GC_TARGETS" | tr ':' '\n')
fi
add_target_root "$CACHE_ROOT/target" ""

PROFILE_PATHS=()
PROFILE_ROOTS=()
PROFILE_OWNERS=()

add_profile() {
  local profile="$1"
  local root="$2"
  local owner="$3"
  local canonical existing
  canonical="$(cd "$profile" && pwd -P)"
  case "$canonical" in
    "$root"/*) ;;
    *)
      echo "[cargo-gc] refusing profile outside target root: $canonical" >&2
      return 0
      ;;
  esac
  if [ ! -f "$canonical/.cargo-lock" ] \
    && [ ! -f "$canonical/.cargo-build-lock" ] \
    && [ ! -f "$canonical/.cargo-artifact-lock" ]; then
    return 0
  fi
  for existing in "${!PROFILE_PATHS[@]}"; do
    if [ "${PROFILE_PATHS[existing]}" = "$canonical" ]; then
      return 0
    fi
  done
  PROFILE_PATHS+=("$canonical")
  PROFILE_ROOTS+=("$root")
  PROFILE_OWNERS+=("$owner")
}

for index in "${!TARGET_ROOTS[@]}"; do
  root="${TARGET_ROOTS[index]}"
  while IFS= read -r -d '' lock_file; do
    add_profile "${lock_file%/*}" "$root" "${TARGET_OWNERS[index]}"
  done < <(find "$root" -mindepth 2 -maxdepth 3 -type f \
    \( -name .cargo-lock -o -name .cargo-build-lock -o -name .cargo-artifact-lock \) \
    -print0)
done

profile_activity() {
  local profile="$1"
  local root="$2"
  local owner="$3"
  local latest=0
  local timestamp
  while IFS= read -r timestamp; do
    [ "$timestamp" -le "$latest" ] || latest="$timestamp"
  done < <(stat -c '%Y' "$profile" "$profile/.cargo-lock" \
    "$profile/.cargo-build-lock" "$profile/.cargo-artifact-lock" \
    "$root/.cargo-build-lock" "$root/.cargo-artifact-lock" \
    "$profile/deps" "$profile/build" "$profile/incremental" 2>/dev/null || true)
  if [ -n "$owner" ]; then
    timestamp="$(git -C "$owner" show -s --format=%ct HEAD 2>/dev/null || echo 0)"
    [ "$timestamp" -le "$latest" ] || latest="$timestamp"
  fi
  printf '%s\n' "$latest"
}

target_process_group_active() {
  local root="$1"
  local lease
  local process_group=""
  for lease in "$root"/.cargo-build-pgid.*; do
    [ -f "$lease" ] || continue
    IFS= read -r process_group <"$lease" || true
    if [[ "$process_group" =~ ^[1-9][0-9]*$ ]] \
      && kill -0 -- "-$process_group" 2>/dev/null; then
      return 0
    fi
  done
  return 1
}

human_bytes() {
  numfmt --to=iec-i --suffix=B "$1"
}

scan_profiles() {
  CANDIDATE_ROWS=()
  TOTAL_BYTES=0
  local index profile size activity
  for index in "${!PROFILE_PATHS[@]}"; do
    profile="${PROFILE_PATHS[index]}"
    [ -d "$profile" ] || continue
    size="$(du -sb "$profile" 2>/dev/null | awk 'END {print $1}' || true)"
    if ! [[ "$size" =~ ^[0-9]+$ ]]; then
      echo "[cargo-gc] target inventory changed during measurement; deferring collection: $profile" >&2
      exit 0
    fi
    activity="$(profile_activity "$profile" "${PROFILE_ROOTS[index]}" "${PROFILE_OWNERS[index]}")"
    TOTAL_BYTES=$((TOTAL_BYTES + size))
    CANDIDATE_ROWS+=("$activity"$'\t'"$size"$'\t'"$index")
  done
}

scan_profiles

if [ "$RECLAIM_NOW" -eq 1 ]; then
  cutoff=$(( $(date +%s) - RECLAIM_MIN_AGE_SECONDS ))
else
  cutoff=$(( $(date +%s) - MIN_AGE_DAYS * 86400 ))
fi

target_has_recent_profile() {
  local root="$1"
  local index activity
  for index in "${!PROFILE_PATHS[@]}"; do
    [ "${PROFILE_ROOTS[index]}" = "$root" ] || continue
    activity="$(profile_activity "${PROFILE_PATHS[index]}" "$root" \
      "${PROFILE_OWNERS[index]}")"
    [ "$activity" -le "$cutoff" ] || return 0
  done
  return 1
}

printf '[cargo-gc] %s across %d Cargo profiles, high %s, low %s\n' \
  "$(human_bytes "$TOTAL_BYTES")" "${#PROFILE_PATHS[@]}" \
  "$(human_bytes "$HIGH_WATER")" "$(human_bytes "$LOW_WATER")"
if [ "$TOTAL_BYTES" -le "$HIGH_WATER" ]; then
  echo "[cargo-gc] below the high-water mark; nothing to prune"
  exit 0
fi

TARGET_LOCK_FDS=()

release_target_locks() {
  local fd
  for fd in "${TARGET_LOCK_FDS[@]}"; do
    eval "exec ${fd}>&-"
  done
  TARGET_LOCK_FDS=()
}

acquire_target_locks() {
  local root="$1"
  local index profile sentinel fd
  TARGET_LOCK_FDS=()
  if target_process_group_active "$root"; then
    return 1
  fi
  for index in "${!PROFILE_PATHS[@]}"; do
    [ "${PROFILE_ROOTS[index]}" = "$root" ] || continue
    profile="${PROFILE_PATHS[index]}"
    for sentinel in \
      "$profile/.cargo-lock" \
      "$profile/.cargo-build-lock" \
      "$profile/.cargo-artifact-lock"; do
      [ -e "$sentinel" ] || continue
      exec {fd}<>"$sentinel"
      if ! flock -n "$fd"; then
        eval "exec ${fd}>&-"
        release_target_locks
        return 1
      fi
      TARGET_LOCK_FDS+=("$fd")
    done
  done
  for sentinel in "$root/.cargo-build-lock" "$root/.cargo-artifact-lock"; do
    [ -e "$sentinel" ] || continue
    exec {fd}<>"$sentinel"
    if ! flock -n "$fd"; then
      eval "exec ${fd}>&-"
      release_target_locks
      return 1
    fi
    TARGET_LOCK_FDS+=("$fd")
  done
}

# Deleting an artifact renews the directory it was in, which would make the
# rest of an idle profile look freshly built and spare it for another age
# window. Both run under the target's locks, so no build's own activity can
# be hidden.
TARGET_DIRECTORY_TIMES=()

remember_target_activity() {
  local root="$1"
  local index profile directory modified
  TARGET_DIRECTORY_TIMES=()
  for index in "${!PROFILE_PATHS[@]}"; do
    [ "${PROFILE_ROOTS[index]}" = "$root" ] || continue
    profile="${PROFILE_PATHS[index]}"
    for directory in "$profile" "$profile/deps" "$profile/build" "$profile/incremental"; do
      modified="$(stat -c '%Y' "$directory" 2>/dev/null || true)"
      [ -z "$modified" ] || TARGET_DIRECTORY_TIMES+=("$modified $directory")
    done
  done
}

restore_target_activity() {
  local entry
  for entry in "${TARGET_DIRECTORY_TIMES[@]}"; do
    [ ! -d "${entry#* }" ] || touch -d "@${entry%% *}" "${entry#* }"
  done
}

CARGO_SWEEP_BIN="$(command -v cargo-sweep || true)"
if [ -z "$CARGO_SWEEP_BIN" ] && [ -x "$HOME/.cargo/bin/cargo-sweep" ]; then
  CARGO_SWEEP_BIN="$HOME/.cargo/bin/cargo-sweep"
fi
if [ -n "$CARGO_SWEEP_BIN" ]; then
  for index in "${!TARGET_ROOTS[@]}"; do
    root="${TARGET_ROOTS[index]}"
    owner="${TARGET_OWNERS[index]}"
    [ "$(basename "$root")" = target ] || continue
    [ -n "$owner" ] && [ -f "$owner/Cargo.toml" ] || continue
    if ! acquire_target_locks "$root"; then
      echo "[cargo-gc] keeping target with a locked profile: $root"
      continue
    fi
    if [ "$RECLAIM_NOW" -eq 1 ]; then
      if target_has_recent_profile "$root"; then
        echo "[cargo-gc] keeping recently active target during reclaim: $root"
        release_target_locks
        continue
      fi
      scan_profiles
      needed=$((TOTAL_BYTES - LOW_WATER))
      if [ "$needed" -le 0 ]; then
        release_target_locks
        break
      fi
      target_bytes="$(du -sb "$root" 2>/dev/null | awk 'END {print $1}' || true)"
      if ! [[ "$target_bytes" =~ ^[0-9]+$ ]]; then
        echo "[cargo-gc] target changed during sizing; preserving it: $root"
        release_target_locks
        continue
      fi
      target_cap=$((target_bytes - needed))
      [ "$target_cap" -ge 1048576 ] || target_cap=1048576
      target_cap_mib=$(( (target_cap + 1048575) / 1048576 ))
      sweep_args=(--maxsize "${target_cap_mib}MB")
    else
      sweep_args=(--time "$MIN_AGE_DAYS")
      [ "$MODE" = apply ] || sweep_args=(--dry-run "${sweep_args[@]}")
    fi
    remember_target_activity "$root"
    # A half-edited Cargo.toml fails the sweep of its own checkout only.
    if ! "$CARGO_SWEEP_BIN" sweep "${sweep_args[@]}" "$(dirname "$root")"; then
      echo "[cargo-gc] artifact sweep failed; continuing without it: $root" >&2
    fi
    restore_target_activity
    release_target_locks
  done
  if [ "$MODE" = apply ]; then
    scan_profiles
    printf '[cargo-gc] post-sweep usage: %s\n' "$(human_bytes "$TOTAL_BYTES")"
    if [ "$TOTAL_BYTES" -le "$LOW_WATER" ]; then
      echo "[cargo-gc] artifact sweep reached the low-water mark; whole profiles were preserved"
      exit 0
    fi
  fi
else
  echo "[cargo-gc] cargo-sweep unavailable; active profiles receive no artifact-level pruning"
fi

release_profile_locks() {
  local fd
  for fd in "${PROFILE_LOCK_FDS[@]}"; do
    eval "exec ${fd}>&-"
  done
  PROFILE_LOCK_FDS=()
}

acquire_profile_locks() {
  local profile="$1"
  local root="$2"
  local sentinel fd
  PROFILE_LOCK_FDS=()
  if target_process_group_active "$root"; then
    return 1
  fi
  for sentinel in \
    "$profile/.cargo-lock" \
    "$profile/.cargo-build-lock" \
    "$profile/.cargo-artifact-lock" \
    "$root/.cargo-build-lock" \
    "$root/.cargo-artifact-lock"; do
    [ -e "$sentinel" ] || continue
    exec {fd}<>"$sentinel"
    if ! flock -n "$fd"; then
      eval "exec ${fd}>&-"
      release_profile_locks
      return 1
    fi
    PROFILE_LOCK_FDS+=("$fd")
  done
  [ "${#PROFILE_LOCK_FDS[@]}" -gt 0 ]
}

clear_profile_preserving_locks() {
  local profile="$1"
  find "$profile" -xdev -mindepth 1 -depth \
    ! -path "$profile/.cargo-lock" \
    ! -path "$profile/.cargo-build-lock" \
    ! -path "$profile/.cargo-artifact-lock" \
    -delete
}

remaining="$TOTAL_BYTES"
removed=0
while IFS=$'\t' read -r activity size index; do
  [ -n "$index" ] || continue
  [ "$remaining" -gt "$LOW_WATER" ] || break
  profile="${PROFILE_PATHS[index]}"
  root="${PROFILE_ROOTS[index]}"
  owner="${PROFILE_OWNERS[index]}"
  needed=$((remaining - LOW_WATER))

  if [ "$activity" -gt "$cutoff" ]; then
    continue
  fi
  if [ "$remaining" -le "$HIGH_WATER" ] && [ "$size" -gt "$needed" ]; then
    printf '[cargo-gc] keeping oversized profile %s above the low-water target: %s\n' \
      "$(human_bytes "$size")" "$profile"
    continue
  fi
  if ! acquire_profile_locks "$profile" "$root"; then
    echo "[cargo-gc] keeping locked profile: $profile"
    continue
  fi
  activity="$(profile_activity "$profile" "$root" "$owner")"
  if [ "$activity" -gt "$cutoff" ]; then
    release_profile_locks
    continue
  fi

  if [ "$MODE" = dry-run ]; then
    printf '[cargo-gc] would clear %s: %s\n' "$(human_bytes "$size")" "$profile"
    reclaimed="$size"
  else
    printf '[cargo-gc] clearing %s: %s\n' "$(human_bytes "$size")" "$profile"
    clear_failed=0
    if ! clear_profile_preserving_locks "$profile"; then
      clear_failed=1
      echo "[cargo-gc] profile changed while clearing; retained remainder: $profile" >&2
    fi
    retained_size="$(du -sb "$profile" 2>/dev/null | awk 'END {print $1}' || true)"
    [[ "$retained_size" =~ ^[0-9]+$ ]] || retained_size=0
    reclaimed=$((size - retained_size))
  fi
  release_profile_locks
  remaining=$((remaining - reclaimed))
  removed=$((removed + reclaimed))
  [ "${clear_failed:-0}" -eq 0 ] || continue
done < <(printf '%s\n' "${CANDIDATE_ROWS[@]:-}" | sort -n -k1,1)

if [ "$remaining" -le "$LOW_WATER" ]; then
  verb=eligible
  [ "$MODE" = dry-run ] || verb=removed
  printf '[cargo-gc] %s %s, projected usage %s\n' \
    "$verb" "$(human_bytes "$removed")" "$(human_bytes "$remaining")"
elif [ "$remaining" -le "$HIGH_WATER" ]; then
  printf '[cargo-gc] pressure cleared at %s; oversized, active, locked, or recent profiles were preserved\n' \
    "$(human_bytes "$remaining")"
else
  printf '[cargo-gc] pressure remains at %s; active, locked, or recent profiles were preserved\n' \
    "$(human_bytes "$remaining")"
fi
