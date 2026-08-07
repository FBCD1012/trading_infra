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
