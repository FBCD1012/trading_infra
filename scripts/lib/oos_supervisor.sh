#!/usr/bin/env bash

# Shared interruptible child lifecycle for long-running research/OOS launchers.
# The sourcing launcher keeps ownership of retries, logging, locks and display text.
STOP_REQUESTED="0"
CHILD_PID=""

request_stop() {
  STOP_REQUESTED="1"
  if [[ -n "$CHILD_PID" ]] && kill -0 "$CHILD_PID" 2>/dev/null; then
    kill "$CHILD_PID" 2>/dev/null || true
  fi
}

run_child() {
  local child_status
  "$@" &
  CHILD_PID=$!
  set +e
  wait "$CHILD_PID"
  child_status=$?
  set -e
  CHILD_PID=""
  if [[ "$STOP_REQUESTED" == "1" ]]; then
    return 130
  fi
  return "$child_status"
}

interruptible_sleep() {
  run_child sleep "$1"
}

oos_supervisor_init() {
  STOP_REQUESTED="0"
  CHILD_PID=""
  trap request_stop INT TERM
}
