#!/usr/bin/env bash

rotate_bounded_log() (
  local path="${1:-}" max_bytes="${2:-}" retention="${3:-}"
  local size lock staged temporary index source target

  if [[ -z "$path" || ! "$max_bytes" =~ ^[1-9][0-9]*$ || ! "$retention" =~ ^[1-9][0-9]*$ ]]; then
    printf 'bounded log rotation requires PATH, positive MAX_BYTES and positive RETENTION\n' >&2
    return 64
  fi
  if [[ -L "$path" ]]; then
    printf 'bounded log rotation refuses symlink: %s\n' "$path" >&2
    return 65
  fi
  if [[ ! -e "$path" ]]; then
    return 0
  fi
  if [[ ! -f "$path" ]]; then
    printf 'bounded log rotation requires a regular file: %s\n' "$path" >&2
    return 65
  fi

  size="$(wc -c <"$path" | tr -d '[:space:]')" || return 74
  [[ "$size" =~ ^[0-9]+$ ]] || return 74
  if ((size < max_bytes)); then
    return 0
  fi

  lock="${path}.rotate.lock"
  staged="${path}.rotating.$$"
  temporary="${path}.1.gz.tmp.$$"
  if ! mkdir "$lock" 2>/dev/null; then
    printf 'bounded log rotation is already active: %s\n' "$path" >&2
    return 75
  fi
  cleanup_bounded_log_rotation() {
    rm -f "$temporary"
    if [[ -f "$staged" && ! -e "$path" ]]; then
      mv "$staged" "$path" 2>/dev/null || true
    fi
    rmdir "$lock" 2>/dev/null || true
  }
  trap cleanup_bounded_log_rotation EXIT HUP INT TERM

  mv "$path" "$staged" || return 74
  if ! gzip -c "$staged" >"$temporary"; then
    printf 'failed to compress bounded log: %s\n' "$path" >&2
    return 74
  fi
  if ! gzip -t "$temporary"; then
    printf 'failed to verify bounded log archive: %s\n' "$path" >&2
    return 74
  fi

  rm -f "${path}.${retention}.gz"
  index=$((retention - 1))
  while ((index >= 1)); do
    source="${path}.${index}.gz"
    target="${path}.$((index + 1)).gz"
    if [[ -e "$source" ]]; then
      [[ -f "$source" && ! -L "$source" ]] || return 65
      mv "$source" "$target" || return 74
    fi
    index=$((index - 1))
  done

  mv "$temporary" "${path}.1.gz" || return 74
  rm -f "$staged"
)

