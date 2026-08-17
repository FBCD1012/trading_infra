#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BINARY="${M4_OOS_BINARY:-$ROOT_DIR/target/release/trading_system}"
SOURCE_DIR="${M4_OOS_SOURCE_DIR:-$ROOT_DIR/logs/ten_minute_m2_future_oos_v2}"
MODEL="${M4_OOS_MODEL:-$ROOT_DIR/artifacts/research_runs/ten_minute_m4_recovery_v2_20260817_r2/m4_dual_head_blended_model_v3.json}"
OUTPUT_DIR="${M4_OOS_OUTPUT_DIR:-$ROOT_DIR/logs/ten_minute_m4_future_oos_v1}"
INTERVAL_SEC="${M4_OOS_INTERVAL_SEC:-15}"
ONCE="0"
STOP_REQUESTED="0"
CHILD_PID=""

usage() {
  printf '%s\n' \
    "Usage: scripts/start_ten_minute_m4_future_oos.sh [options]" \
    "" \
    "  --binary PATH       Prebuilt release binary" \
    "  --source-dir PATH   M2/M3 live-shadow OOS directory" \
    "  --model PATH        Frozen M4 dual-head blended v3 model" \
    "  --output-dir PATH   Dedicated M4 future-OOS directory" \
    "  --interval-sec N    Poll interval in seconds (default: 15)" \
    "  --once              Initialize if needed, then update/status once" \
    "  -h, --help          Show this help"
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --binary) BINARY="${2:?missing value for --binary}"; shift 2 ;;
    --source-dir) SOURCE_DIR="${2:?missing value for --source-dir}"; shift 2 ;;
    --model) MODEL="${2:?missing value for --model}"; shift 2 ;;
    --output-dir) OUTPUT_DIR="${2:?missing value for --output-dir}"; shift 2 ;;
    --interval-sec) INTERVAL_SEC="${2:?missing value for --interval-sec}"; shift 2 ;;
    --once) ONCE="1"; shift ;;
    -h|--help) usage; exit 0 ;;
    *) printf 'unknown option: %s\n' "$1" >&2; usage >&2; exit 2 ;;
  esac
done

if [[ ! -x "$BINARY" ]]; then
  printf 'M4 future OOS release binary is missing or not executable: %s\n' "$BINARY" >&2
  exit 78
fi
if [[ ! -f "$SOURCE_DIR/m2_live_shadow_state_v1.json" ]]; then
  printf 'M4 future OOS live source state is missing: %s\n' "$SOURCE_DIR/m2_live_shadow_state_v1.json" >&2
  exit 78
fi
if [[ ! -f "$MODEL" ]]; then
  printf 'M4 future OOS model is missing: %s\n' "$MODEL" >&2
  exit 78
fi
if [[ ! "$INTERVAL_SEC" =~ ^[1-9][0-9]*$ ]]; then
  printf 'M4 future OOS interval must be a positive integer: %s\n' "$INTERVAL_SEC" >&2
  exit 2
fi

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

trap request_stop INT TERM

if [[ ! -f "$OUTPUT_DIR/m4_future_oos_state_v1.json" ]]; then
  run_child "$BINARY" ten-minute-m4 oos init \
    --source-dir "$SOURCE_DIR" \
    --model "$MODEL" \
    --output-dir "$OUTPUT_DIR"
fi

while [[ "$STOP_REQUESTED" == "0" ]]; do
  run_child "$BINARY" ten-minute-m4 oos update --output-dir "$OUTPUT_DIR"
  [[ "$STOP_REQUESTED" == "1" ]] && break

  run_child "$BINARY" ten-minute-m4 oos status --output-dir "$OUTPUT_DIR"
  [[ "$ONCE" == "1" || "$STOP_REQUESTED" == "1" ]] && break

  run_child sleep "$INTERVAL_SEC"
done
