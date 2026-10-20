#!/usr/bin/env bash
# FD 8/9 belong to the launcher only, not gateway/source/consumer workers.
shock_oos_acquire_launcher_lease() {
  local output="$1" supervisor="$2"
  local helper="$ROOT_DIR/scripts/lib/shock_oos_lease.py"
  python3 "$helper" check "$output" "$supervisor" || return $?
  if python3 "$helper" inherited "$output" "$supervisor"; then return 0; fi
  mkdir -p "$output" "$supervisor"
  exec 8>>"$output/.launcher.lease" 9>>"$supervisor/.launcher.lease"
  python3 "$helper" acquire "$output" "$supervisor"
}
