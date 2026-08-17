#!/usr/bin/env bash

verified_project_binary() {
  local pid="$1"
  local project_root="$2"
  local command_line process_cwd

  command_line="$(ps -p "$pid" -o command= 2>/dev/null)" || return 1
  [[ -n "$command_line" ]] || return 1
  if [[ "$command_line" == *"$project_root/target/debug/trading_system"* ]] \
    || [[ "$command_line" == *"$project_root/target/release/trading_system"* ]] \
    || [[ "$command_line" == *"$project_root/target/debug/trading_research"* ]] \
    || [[ "$command_line" == *"$project_root/target/release/trading_research"* ]]; then
    return 0
  fi
  process_cwd="$(lsof -a -p "$pid" -d cwd -Fn 2>/dev/null | sed -n 's/^n//p' | head -n 1)"
  [[ "$process_cwd" == "$project_root" ]] \
    && [[ "$command_line" == *"target/debug/trading_system"* \
      || "$command_line" == *"target/release/trading_system"* \
      || "$command_line" == *"target/debug/trading_research"* \
      || "$command_line" == *"target/release/trading_research"* ]]
}

stop_verified_project_process_tree() {
  local pid="$1"
  local project_root="$2"
  local grace_sec="${3:-5}"

  process_is_running "$pid" || return 0
  verified_project_binary "$pid" "$project_root" || return 2
  echo "[清理] 停止旧交易系统进程树 pid=${pid}" >&2
  stop_process_tree "$pid" "$grace_sec"
  process_is_running "$pid" && return 1
  return 0
}
