#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$ROOT_DIR/scripts/lib/single_instance.sh"
BINARY="${TRADING_RESEARCH_BIN_PATH:-${TRADING_SYSTEM_BIN_PATH:-${M2_SHADOW_BINARY:-$ROOT_DIR/target/release/trading_research}}}"
SAMPLES="${M2_SAMPLES_PATH:-$ROOT_DIR/logs/ten_minute_pricing_samples_v4.csv}"
OUTPUT_DIR="${M2_OUTPUT_DIR:-$ROOT_DIR/logs/ten_minute_m2_future_oos_v2}"
INTERVAL_SEC="${M2_SHADOW_INTERVAL_SEC:-5}"
ONCE="0"
STOP_REQUESTED="0"
CHILD_PID=""
RUNTIME_LOCK_ACQUIRED="0"

usage() {
  printf '%s\n' \
    "Usage: scripts/start_ten_minute_m2_shadow.sh [options]" \
    "" \
    "  --binary PATH       Prebuilt release binary" \
    "  --samples PATH      Ten-minute pricing sample stream" \
    "  --output-dir PATH   Initialized M2 future-OOS directory" \
    "  --interval-sec N    Poll interval in seconds (default: 5)" \
    "  --once              Update once and exit" \
    "  -h, --help          Show this help"
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --binary)
      BINARY="${2:?missing value for --binary}"
      shift 2
      ;;
    --samples)
      SAMPLES="${2:?missing value for --samples}"
      shift 2
      ;;
    --output-dir)
      OUTPUT_DIR="${2:?missing value for --output-dir}"
      shift 2
      ;;
    --interval-sec)
      INTERVAL_SEC="${2:?missing value for --interval-sec}"
      shift 2
      ;;
    --once)
      ONCE="1"
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      printf 'unknown option: %s\n' "$1" >&2
      usage >&2
      exit 2
      ;;
  esac
done

if [[ ! -x "$BINARY" ]]; then
  printf 'M2 live shadow release binary is missing or not executable: %s\n' "$BINARY" >&2
  exit 1
fi
if [[ ! -f "$SAMPLES" ]]; then
  printf 'M2 live sample stream is missing: %s\n' "$SAMPLES" >&2
  exit 1
fi
if [[ ! -f "$OUTPUT_DIR/m2_future_oos_state_v2.json" ]]; then
  printf 'M2 future OOS identity is missing: %s\n' "$OUTPUT_DIR/m2_future_oos_state_v2.json" >&2
  exit 1
fi
for model_file in m2_z_only.v2.json m2_z_momentum.v2.json m3_distance_shadow.v2.json; do
  if [[ ! -f "$OUTPUT_DIR/models/$model_file" ]]; then
    printf 'M2 frozen model is missing: %s\n' "$OUTPUT_DIR/models/$model_file" >&2
    exit 1
  fi
done
if [[ ! "$INTERVAL_SEC" =~ ^[1-9][0-9]*$ ]]; then
  printf 'M2 live shadow interval must be a positive integer: %s\n' "$INTERVAL_SEC" >&2
  exit 2
fi

RUNTIME_LOCK_DIR="${M2_SHADOW_RUNTIME_LOCK_DIR:-$OUTPUT_DIR/m2_shadow_runtime_v1.lock}"
mkdir -p "$(dirname "$RUNTIME_LOCK_DIR")"
lock_status=0
acquire_single_instance_lock \
  "$RUNTIME_LOCK_DIR" \
  "scripts/start_ten_minute_m2_shadow.sh" || lock_status=$?
if [[ "$lock_status" == "2" ]]; then
  printf 'M2 live shadow launcher already has a live owner: %s\n' "$RUNTIME_LOCK_DIR" >&2
  exit 78
fi
if [[ "$lock_status" != "0" ]]; then
  printf 'M2 live shadow launcher lock could not be acquired: %s (status=%s)\n' \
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
  if [[ "$STOP_REQUESTED" == "1" ]]; then
    return 130
  fi
  return "$child_status"
}

trap release_runtime_lock EXIT
trap request_stop INT TERM

while [[ "$STOP_REQUESTED" == "0" ]]; do
  update_status=0
  run_child "$BINARY" ten-minute-m2 shadow update \
    --output-dir "$OUTPUT_DIR" \
    --samples "$SAMPLES" || update_status=$?
  [[ "$STOP_REQUESTED" == "1" ]] && break
  if [[ "$update_status" != "0" ]]; then
    printf '[M2 shadow] update failed status=%s; retrying\n' "$update_status" >&2
  fi
  [[ "$ONCE" == "1" ]] && break
  run_child sleep "$INTERVAL_SEC" || true
done
