#!/usr/bin/env bash

single_instance_lock_is_live() {
  local lock_dir="$1"
  local expected_command="$2"
  local owner_pid owner_command

  [[ -r "${lock_dir}/pid" ]] || return 1
  owner_pid="$(tr -d '[:space:]' < "${lock_dir}/pid")"
  [[ "$owner_pid" =~ ^[0-9]+$ ]] || return 1
  kill -0 "$owner_pid" 2>/dev/null || return 1
  if owner_command="$(ps -p "$owner_pid" -o command= 2>/dev/null)" \
    && [[ -n "$owner_command" ]]; then
    [[ "$owner_command" == *"$expected_command"* ]]
    return
  fi
  # Restricted runtimes may deny process inspection even though signal probing
  # is allowed. In that case a live recorded PID remains the safest owner test.
  return 0
}

verified_single_instance_owner_pid() {
  local lock_dir="$1"
  local expected_command="$2"
  local owner_pid owner_command

  [[ -r "${lock_dir}/pid" ]] || return 1
  owner_pid="$(tr -d '[:space:]' < "${lock_dir}/pid")"
  [[ "$owner_pid" =~ ^[0-9]+$ ]] || return 1
  kill -0 "$owner_pid" 2>/dev/null || return 1
  owner_command="$(ps -p "$owner_pid" -o command= 2>/dev/null)" || return 1
  [[ -n "$owner_command" && "$owner_command" == *"$expected_command"* ]] || return 1
  printf '%s\n' "$owner_pid"
}

acquire_single_instance_takeover_guard() {
  local lock_dir="$1"
  local guard_dir="${lock_dir}.takeover"
  local owner_pid=""

  if mkdir "$guard_dir" 2>/dev/null; then
    printf '%s\n' "$$" > "${guard_dir}/pid"
    return 0
  fi
  if [[ -r "${guard_dir}/pid" ]]; then
    owner_pid="$(tr -d '[:space:]' < "${guard_dir}/pid")"
  fi
  if [[ "$owner_pid" =~ ^[0-9]+$ ]] && kill -0 "$owner_pid" 2>/dev/null; then
    return 2
  fi
  rm -f "${guard_dir}/pid"
  rmdir "$guard_dir" 2>/dev/null || return 1
  mkdir "$guard_dir" || return 1
  printf '%s\n' "$$" > "${guard_dir}/pid"
}

release_single_instance_takeover_guard() {
  local lock_dir="$1"
  local guard_dir="${lock_dir}.takeover"
  local owner_pid=""

  if [[ -r "${guard_dir}/pid" ]]; then
    owner_pid="$(tr -d '[:space:]' < "${guard_dir}/pid")"
  fi
  [[ "$owner_pid" == "$$" ]] || return 0
  rm -f "${guard_dir}/pid"
  rmdir "$guard_dir" 2>/dev/null || true
}

replace_live_single_instance_lock() {
  local lock_dir="$1"
  local expected_command="$2"
  local grace_sec="${3:-60}"
  local lock_status=0
  local guard_status=0
  local owner_pid current_owner result=0

  acquire_single_instance_lock "$lock_dir" "$expected_command" || lock_status=$?
  [[ "$lock_status" == "0" ]] && return 0
  [[ "$lock_status" == "2" ]] || return "$lock_status"

  owner_pid="$(verified_single_instance_owner_pid "$lock_dir" "$expected_command")" || return 3
  acquire_single_instance_takeover_guard "$lock_dir" || guard_status=$?
  [[ "$guard_status" == "0" ]] || return 4

  current_owner="$(verified_single_instance_owner_pid "$lock_dir" "$expected_command")" || current_owner=""
  if [[ -n "$current_owner" && "$current_owner" != "$owner_pid" ]]; then
    release_single_instance_takeover_guard "$lock_dir"
    return 5
  fi

  if [[ -n "$current_owner" ]]; then
    echo "[接管] 停止旧完整策略会话 pid=${owner_pid}" >&2
    request_process_stop "$owner_pid"
    if ! wait_for_processes_stop "$grace_sec" "$owner_pid"; then
      echo "[接管] 旧会话未在 ${grace_sec}s 内退出，清理已验证进程树 pid=${owner_pid}" >&2
      stop_process_tree "$owner_pid" 3
    fi
  fi

  if process_is_running "$owner_pid"; then
    result=6
  else
    lock_status=0
    acquire_single_instance_lock "$lock_dir" "$expected_command" || lock_status=$?
    [[ "$lock_status" == "0" ]] || result=7
  fi
  release_single_instance_takeover_guard "$lock_dir"
  return "$result"
}

acquire_single_instance_lock() {
  local lock_dir="$1"
  local expected_command="$2"

  if mkdir "$lock_dir" 2>/dev/null; then
    printf '%s\n' "$$" > "${lock_dir}/pid"
    return 0
  fi
  if single_instance_lock_is_live "$lock_dir" "$expected_command"; then
    return 2
  fi

  rm -f "${lock_dir}/pid"
  rmdir "$lock_dir" 2>/dev/null || return 1
  mkdir "$lock_dir" || return 1
  printf '%s\n' "$$" > "${lock_dir}/pid"
}

release_single_instance_lock() {
  local lock_dir="$1"
  local owner_pid=""

  if [[ -r "${lock_dir}/pid" ]]; then
    owner_pid="$(tr -d '[:space:]' < "${lock_dir}/pid")"
  fi
  [[ "$owner_pid" == "$$" ]] || return 0
  rm -f "${lock_dir}/pid"
  rmdir "$lock_dir" 2>/dev/null || true
}
