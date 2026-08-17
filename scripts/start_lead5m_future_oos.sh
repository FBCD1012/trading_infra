#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BINARY="${LEAD5M_BINARY:-$ROOT_DIR/target/release/trading_research}"
POLY_MARKOUTS="${LEAD5M_POLY_MARKOUTS:-/Users/dongqing/trading_system/logs/poly_two_leg_markouts_v4.csv}"
OUTPUT_DIR="${LEAD5M_OUTPUT_DIR:-/Users/dongqing/trading_system/logs/lead5m_future_oos_v1}"
INTERVAL_SEC="${LEAD5M_INTERVAL_SEC:-60}"
ONCE="0"
STOP_REQUESTED="0"
CHILD_PID=""

usage() {
  printf '%s\n' \
    "Usage: scripts/start_lead5m_future_oos.sh [options]" \
    "" \
    "  --binary PATH          Prebuilt release binary" \
    "  --poly-markouts PATH   Existing Poly two-leg markout stream" \
    "  --output-dir PATH      Previously initialized future-OOS directory" \
    "  --interval-sec N       Poll interval in seconds (default: 60)" \
    "  --once                 Run one update and one status read" \
    "  -h, --help             Show this help"
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --binary)
      BINARY="${2:?missing value for --binary}"
      shift 2
      ;;
    --poly-markouts)
      POLY_MARKOUTS="${2:?missing value for --poly-markouts}"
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
  printf 'Lead5m release binary is missing or not executable: %s\n' "$BINARY" >&2
  exit 1
fi
if [[ ! -f "$POLY_MARKOUTS" ]]; then
  printf 'Lead5m Poly markout stream is missing: %s\n' "$POLY_MARKOUTS" >&2
  exit 1
fi
if [[ ! "$INTERVAL_SEC" =~ ^[1-9][0-9]*$ ]]; then
  printf 'Lead5m interval must be a positive integer: %s\n' "$INTERVAL_SEC" >&2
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

interruptible_sleep() {
  run_child sleep "$1"
}

trap request_stop INT TERM

while [[ "$STOP_REQUESTED" == "0" ]]; do
  run_child "$BINARY" ten-minute-m0-lead5m-oos update \
    --poly-markouts "$POLY_MARKOUTS" \
    --output-dir "$OUTPUT_DIR"
  [[ "$STOP_REQUESTED" == "1" ]] && break

  run_child "$BINARY" ten-minute-m0-lead5m-oos status \
    --output-dir "$OUTPUT_DIR"
  [[ "$ONCE" == "1" || "$STOP_REQUESTED" == "1" ]] && break

  interruptible_sleep "$INTERVAL_SEC" || true
done
