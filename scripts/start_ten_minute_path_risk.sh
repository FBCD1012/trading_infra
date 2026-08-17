#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$ROOT_DIR/scripts/lib/single_instance.sh"

BINARY="${PATH_RISK_BINARY_PATH:-$ROOT_DIR/target/release/trading_research}"
OUTPUT_DIR="${PATH_RISK_OUTPUT_DIR:-$ROOT_DIR/artifacts/research_runs/ten_minute_path_risk_oos_v1}"
INTERVAL_SEC="${PATH_RISK_INTERVAL_SEC:-5}"
ONCE="0"
STOP_REQUESTED="0"
CHILD_PID=""
RUNTIME_LOCK_ACQUIRED="0"

usage() {
  printf '%s\n' \
    "Usage: scripts/start_ten_minute_path_risk.sh [options]" \
    "" \
    "  --binary PATH       Prebuilt release binary" \
    "  --output-dir PATH   Initialized standalone PathRisk OOS directory" \
    "  --interval-sec N    Poll interval in seconds (default: 5)" \
    "  --once              Update and render once" \
    "  -h, --help          Show this help"
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --binary) BINARY="${2:?missing value for --binary}"; shift 2 ;;
    --output-dir) OUTPUT_DIR="${2:?missing value for --output-dir}"; shift 2 ;;
    --interval-sec) INTERVAL_SEC="${2:?missing value for --interval-sec}"; shift 2 ;;
    --once) ONCE="1"; shift ;;
    -h|--help) usage; exit 0 ;;
    *) printf 'unknown option: %s\n' "$1" >&2; usage >&2; exit 2 ;;
  esac
done

if [[ ! -x "$BINARY" ]]; then
  printf 'PathRisk release binary is missing or not executable: %s\n' "$BINARY" >&2
  exit 1
fi
if [[ ! -f "$OUTPUT_DIR/path_risk_identity_v1.json" ]]; then
  printf 'PathRisk OOS is not initialized: %s\n' "$OUTPUT_DIR/path_risk_identity_v1.json" >&2
  exit 1
fi
if [[ ! "$INTERVAL_SEC" =~ ^[1-9][0-9]*$ ]]; then
  printf 'PathRisk interval must be a positive integer: %s\n' "$INTERVAL_SEC" >&2
  exit 2
fi

STATE_FILE="$OUTPUT_DIR/path_risk_runtime_state_v1.json"
CURSOR_FILE="$OUTPUT_DIR/path_risk_dashboard_cursor_v1.json"
CONSOLE_LOG="$OUTPUT_DIR/path_risk_console_v1.log"
UPDATE_LOG="$OUTPUT_DIR/path_risk_update_v1.log"
RUNTIME_LOCK_DIR="${PATH_RISK_LAUNCHER_LOCK_DIR:-$OUTPUT_DIR/path_risk_launcher_v1.lock}"
mkdir -p "$(dirname "$RUNTIME_LOCK_DIR")"
lock_status=0
acquire_single_instance_lock \
  "$RUNTIME_LOCK_DIR" \
  "scripts/start_ten_minute_path_risk.sh" || lock_status=$?
if [[ "$lock_status" == "2" ]]; then
  printf 'PathRisk launcher already has a live owner: %s\n' "$RUNTIME_LOCK_DIR" >&2
  exit 78
fi
if [[ "$lock_status" != "0" ]]; then
  printf 'PathRisk launcher lock could not be acquired: %s (status=%s)\n' \
    "$RUNTIME_LOCK_DIR" "$lock_status" >&2
  exit 1
fi
RUNTIME_LOCK_ACQUIRED="1"

request_stop() {
  STOP_REQUESTED="1"
  if [[ -n "$CHILD_PID" ]] && kill -0 "$CHILD_PID" 2>/dev/null; then
    kill "$CHILD_PID" 2>/dev/null || true
  fi
}

release_runtime_lock() {
  if [[ "$RUNTIME_LOCK_ACQUIRED" == "1" ]]; then
    release_single_instance_lock "$RUNTIME_LOCK_DIR"
    RUNTIME_LOCK_ACQUIRED="0"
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
  [[ "$STOP_REQUESTED" == "1" ]] && return 130
  return "$child_status"
}

trap release_runtime_lock EXIT
trap request_stop INT TERM

printf '[PathRisk] 独立路径预测已启动 | RESEARCH ONLY | NO TRADE\n'
while [[ "$STOP_REQUESTED" == "0" ]]; do
  update_status=0
  run_child "$BINARY" ten-minute-path-risk oos update --output-dir "$OUTPUT_DIR" \
    >>"$UPDATE_LOG" 2>&1 || update_status=$?
  [[ "$STOP_REQUESTED" == "1" ]] && break
  if [[ "$update_status" != "0" ]]; then
    printf '[PathRisk] update failed status=%s; retrying\n' "$update_status" | tee -a "$CONSOLE_LOG" >&2
  elif [[ -f "$STATE_FILE" ]]; then
    rendered="$(python3 "$ROOT_DIR/scripts/lib/ten_minute_path_risk_dashboard.py" \
      --state "$STATE_FILE" --cursor "$CURSOR_FILE")"
    if [[ -n "$rendered" ]]; then
      printf '%s\n' "$rendered" | tee -a "$CONSOLE_LOG"
    fi
  fi
  [[ "$ONCE" == "1" ]] && break
  run_child sleep "$INTERVAL_SEC" || true
done
