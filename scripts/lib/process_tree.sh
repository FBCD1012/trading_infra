#!/usr/bin/env bash

# Bounded process-tree shutdown for Bash 3.2+ (the macOS system Bash).

process_is_running() {
  local pid="${1:-}"
  local state
  [[ -n "$pid" ]] || return 1
  state="$(ps -p "$pid" -o stat= 2>/dev/null | awk 'NF { print $1; exit }')"
  [[ -n "$state" && "$state" != Z* ]]
}

interruptible_sleep() {
  local remaining="${1:-0}"
  [[ "$remaining" =~ ^[0-9]+$ ]] || return 2
  while ((remaining > 0)); do
    sleep 1
    remaining=$((remaining - 1))
  done
}

begin_process_cleanup() {
  # EXIT must not call cleanup recursively. Repeated terminal signals must be
  # ignored until the coordinator has reaped every child.
  trap - EXIT
  trap '' INT TERM HUP
}

FORCE_CLEANUP_PIDS=""
FORCE_CLEANUP_ACTIVE="0"

force_process_cleanup_now() {
  local pid
  [[ "$FORCE_CLEANUP_ACTIVE" == "0" ]] || return
  FORCE_CLEANUP_ACTIVE="1"
  trap - INT TERM HUP EXIT
  echo "[强制] 再次收到退出信号，立即结束剩余后台任务" >&2
  for pid in $FORCE_CLEANUP_PIDS; do
    stop_process_tree "$pid" 0
  done
  exit 130
}

arm_force_cleanup_on_second_signal() {
  FORCE_CLEANUP_PIDS="$*"
  trap 'force_process_cleanup_now' INT TERM HUP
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

request_process_stop() {
  local pid="${1:-}"
  local signal_name="${2:-TERM}"

  [[ -n "$pid" ]] || return 0
  kill -0 "$pid" 2>/dev/null || return 0
  kill "-${signal_name}" "$pid" 2>/dev/null || true
}

wait_for_processes_stop() {
  local grace_sec="${1:-${PROCESS_STOP_GRACE_SEC:-2}}"
  local attempts attempt pid
  shift || true

  attempts="$(awk -v seconds="$grace_sec" 'BEGIN {
    count = int((seconds / 0.05) + 0.999)
    if (count < 1) count = 1
    print count
  }')"
  for ((attempt = 0; attempt < attempts; attempt++)); do
    local any_running="0"
    for pid in "$@"; do
      if process_is_running "$pid"; then
        any_running="1"
        break
      fi
    done
    if [[ "$any_running" == "0" ]]; then
      return 0
    fi
    sleep 0.05
  done
  return 1
}

force_and_reap_process() {
  local pid="${1:-}"
  local label="${2:-process}"

  [[ -n "$pid" ]] || return 0
  if process_is_running "$pid"; then
    echo "[强制] ${label} 未及时退出，发送 SIGKILL pid=${pid}" >&2
    kill -KILL "$pid" 2>/dev/null || true
  fi
  wait "$pid" 2>/dev/null || true
}

finish_process_stop() {
  local pid="${1:-}"
  local label="${2:-process}"
  local grace_sec="${3:-${PROCESS_STOP_GRACE_SEC:-70}}"
  local attempts attempt

  [[ -n "$pid" ]] || return 0
  attempts="$(awk -v seconds="$grace_sec" 'BEGIN {
    count = int((seconds / 0.05) + 0.999)
    if (count < 1) count = 1
    print count
  }')"
  for ((attempt = 0; attempt < attempts; attempt++)); do
    if ! process_is_running "$pid"; then
      wait "$pid" 2>/dev/null || true
      return 0
    fi
    sleep 0.05
  done

  if process_is_running "$pid"; then
    echo "[强制] ${label} 超过 ${grace_sec}s 未退出，发送 SIGKILL pid=${pid}" >&2
    kill -KILL "$pid" 2>/dev/null || true
  fi
  wait "$pid" 2>/dev/null || true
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

stop_process_trees_parallel() {
  local grace_sec="${1:-${PROCESS_STOP_GRACE_SEC:-30}}"
  local quiet="${PROCESS_STOP_QUIET:-0}"
  local outer_report=0
  [[ "${PROCESS_STOP_REPORT_OWNER:-}" != outer ]] || outer_report=1
  local roots="" captured_pids="" tree root_pid pid
  local attempts attempt remaining last_reported_second="-1" child_status failed_status=0
  shift || true

  for root_pid in "$@"; do
    [[ -n "$root_pid" ]] || continue
    roots="${roots} ${root_pid}"
    if process_is_running "$root_pid"; then
      tree="$(process_tree_snapshot "$root_pid")"
      captured_pids="${captured_pids}"$'\n'"${tree}"
    fi
  done
  [[ -n "$roots" ]] || return 0

  # Keep the complete pre-stop snapshot available to the second-signal force
  # path, including descendants that may become orphaned during shutdown.
  FORCE_CLEANUP_PIDS="$captured_pids"
  if ((outer_report == 1)); then
    : # The composed launcher owns progress and whole-workflow completion.
  elif [[ "$quiet" == 1 ]]; then
    if [[ -t 2 ]]; then printf '\r\033[2K' >&2; fi
    printf '[停止] 正在并行排空自有进程并保存检查点' >&2
    if [[ ! -t 2 ]]; then printf '\n' >&2; fi
  else
    printf '[停止] 正在并行排空自有进程 · 最长%ss；再次Ctrl-C立即强制退出\n' "$grace_sec" >&2
  fi

  # Every root receives TERM before any waiting starts, so grace periods do
  # not accumulate across OOS, supervisor, and the market-data owner.
  for root_pid in $roots; do
    request_process_stop "$root_pid" TERM
  done

  attempts="$(awk -v seconds="$grace_sec" 'BEGIN {
    count = int((seconds / 0.05) + 0.999)
    if (count < 1) count = 1
    print count
  }')"
  for ((attempt = 0; attempt < attempts; attempt++)); do
    remaining=0
    for pid in $captured_pids; do
      process_is_running "$pid" && remaining=$((remaining + 1))
    done
    if ((remaining == 0)); then
      for root_pid in $roots; do
        child_status=0
        wait "$root_pid" 2>/dev/null || child_status=$?
        case "$child_status" in 0|130|143) ;; *) failed_status="$child_status" ;; esac
      done
      if ((failed_status != 0)); then
        printf '\n[停止失败] 自有子进程退出码=%s；请检查写入/检查点日志\n' "$failed_status" >&2
        return "$failed_status"
      fi
      if ((outer_report == 1)); then return 0; fi
      if [[ "$quiet" == 1 && -t 2 ]]; then printf '\r\033[2K' >&2; fi
      if [[ "$quiet" == 1 ]]; then
        printf '[停止] 所有自有进程已退出\n' >&2
      else
        printf '[停止] 所有自有进程已安全退出\n' >&2
      fi
      return 0
    fi
    if ((attempt % 20 == 0)) && ((attempt / 20 != last_reported_second)); then
      last_reported_second=$((attempt / 20))
      if ((outer_report == 1)); then
        :
      elif [[ "$quiet" != 1 ]]; then
        printf '[停止] 排空中 · 剩余进程=%s · %ss/%ss\n' \
          "$remaining" "$last_reported_second" "$grace_sec" >&2
      elif [[ -t 2 ]]; then
        printf '\r\033[2K[停止] 保存检查点 · 剩余进程=%s' "$remaining" >&2
      fi
    fi
    sleep 0.05
  done

  if [[ "$quiet" == 1 && -t 2 ]]; then printf '\r\033[2K' >&2; fi
  if [[ "${PROCESS_STOP_FORCE:-1}" == 0 ]]; then
    printf '[停止未完成] 排空超过%ss；保留仍在写入的进程，不发送KILL\n' "$grace_sec" >&2
    return 1
  fi
  printf '[强制] 并行排空超过%ss，结束剩余进程\n' "$grace_sec" >&2
  for pid in $captured_pids; do
    if process_is_running "$pid"; then
      kill -KILL "$pid" 2>/dev/null || true
    fi
  done
  for root_pid in $roots; do wait "$root_pid" 2>/dev/null || true; done
}
