#!/usr/bin/env bash

# Bounded process-tree shutdown for Bash 3.2+ (the macOS system Bash).

process_is_running() {
  local pid="${1:-}"
  [[ -n "$pid" ]] && kill -0 "$pid" 2>/dev/null
}

begin_process_cleanup() {
  # EXIT must not call cleanup recursively. Repeated terminal signals must be
  # ignored until the coordinator has reaped every child.
  trap - EXIT
  trap '' INT TERM HUP
}

process_tree_snapshot() {
  local root_pid="${1:-}"
  local snapshot known frontier next_frontier
  local parent_pid pid ppid

  [[ -n "$root_pid" ]] || return 0
  snapshot="$(ps -axo pid=,ppid= 2>/dev/null || true)"
  known=" ${root_pid} "
  frontier="$root_pid"
  printf '%s\n' "$root_pid"

  while [[ -n "$frontier" ]]; do
    next_frontier=""
    for parent_pid in $frontier; do
      while read -r pid ppid; do
        [[ -n "$pid" && "$ppid" == "$parent_pid" ]] || continue
        case "$known" in
          *" ${pid} "*) continue ;;
        esac
        known="${known}${pid} "
        next_frontier="${next_frontier} ${pid}"
        printf '%s\n' "$pid"
      done <<< "$snapshot"
    done
    frontier="$next_frontier"
  done
}

process_list_is_running() {
  local pid
  for pid in $1; do
    if process_is_running "$pid"; then
      return 0
    fi
  done
  return 1
}

stop_process_tree() {
  local root_pid="${1:-}"
  local grace_sec="${2:-${PROCESS_STOP_GRACE_SEC:-3}}"
  local captured_pids refreshed_pids pid attempts attempt

  process_is_running "$root_pid" || return 0
  captured_pids="$(process_tree_snapshot "$root_pid")"

  # Give the root process time to run its own cleanup. Keep the snapshot so
  # descendants that become orphans can still be reclaimed.
  kill -TERM "$root_pid" 2>/dev/null || true
  attempts="$(awk -v seconds="$grace_sec" 'BEGIN {
    count = int((seconds / 0.05) + 0.999)
    if (count < 1) count = 1
    print count
  }')"
  for ((attempt = 0; attempt < attempts; attempt++)); do
    if ! process_list_is_running "$captured_pids"; then
      wait "$root_pid" 2>/dev/null || true
      return 0
    fi
    sleep 0.05
  done

  if process_is_running "$root_pid"; then
    refreshed_pids="$(process_tree_snapshot "$root_pid")"
    captured_pids="${captured_pids}"$'\n'"${refreshed_pids}"
  fi

  # A child may ignore TERM or its parent may exit before reaping it.
  for pid in $captured_pids; do
    kill -TERM "$pid" 2>/dev/null || true
  done
  for ((attempt = 0; attempt < 4; attempt++)); do
    if ! process_list_is_running "$captured_pids"; then
      wait "$root_pid" 2>/dev/null || true
      return 0
    fi
    sleep 0.05
  done
  for pid in $captured_pids; do
    if process_is_running "$pid"; then
      kill -KILL "$pid" 2>/dev/null || true
    fi
  done
  wait "$root_pid" 2>/dev/null || true
}
