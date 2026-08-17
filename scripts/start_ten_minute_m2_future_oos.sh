#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BINARY="${M2_OOS_BINARY:-$ROOT_DIR/target/release/trading_research}"
MARKOUTS="${M2_OOS_MARKOUTS:-/Users/dongqing/trading_system/logs/ten_minute_pricing_markouts_v4.csv}"
MICROSTRUCTURE="${M2_OOS_MICROSTRUCTURE:-/Users/dongqing/trading_system/logs/microstructure_state_samples_v4.csv}"
MODELS_DIR="${M2_OOS_MODELS_DIR:-}"
OUTPUT_DIR="${M2_OOS_OUTPUT_DIR:-/Users/dongqing/trading_system/logs/ten_minute_m2_future_oos_v2}"
INTERVAL_SEC="${M2_OOS_INTERVAL_SEC:-60}"
ONCE="0"
STOP_REQUESTED="0"
CHILD_PID=""

usage() {
  printf '%s\n' \
    "Usage: scripts/start_ten_minute_m2_future_oos.sh [options]" \
    "" \
    "  --binary PATH          Prebuilt release binary" \
    "  --markouts PATH        Ten-minute pricing markout stream" \
    "  --microstructure PATH  Microstructure state stream" \
    "  --models-dir PATH      Frozen M2/M3 v2 model directory" \
    "  --output-dir PATH      Dedicated future-OOS directory" \
    "  --interval-sec N       Poll interval in seconds (default: 60)" \
    "  --once                 Initialize if needed, then update/status once" \
    "  -h, --help             Show this help"
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --binary)
      BINARY="${2:?missing value for --binary}"
      shift 2
      ;;
    --markouts)
      MARKOUTS="${2:?missing value for --markouts}"
      shift 2
      ;;
    --microstructure)
      MICROSTRUCTURE="${2:?missing value for --microstructure}"
      shift 2
      ;;
    --models-dir)
      MODELS_DIR="${2:?missing value for --models-dir}"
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

if [[ -z "$MODELS_DIR" ]]; then
  if [[ -f "$OUTPUT_DIR/m2_future_oos_state_v2.json" ]]; then
    MODELS_DIR="$OUTPUT_DIR/models"
  else
    MODELS_DIR="$ROOT_DIR/artifacts/research_runs/ten_minute_m2_v2_20260813/models"
  fi
fi

if [[ ! -x "$BINARY" ]]; then
  printf 'M2 future OOS release binary is missing or not executable: %s\n' "$BINARY" >&2
  exit 78
fi
if [[ ! -f "$MARKOUTS" ]]; then
  printf 'M2 markout stream is missing: %s\n' "$MARKOUTS" >&2
  exit 78
fi
if [[ ! -f "$MICROSTRUCTURE" ]]; then
  printf 'M2 microstructure stream is missing: %s\n' "$MICROSTRUCTURE" >&2
  exit 78
fi
for model in m2_z_only.v2 m2_z_momentum.v2 m3_distance_shadow.v2; do
  if [[ ! -f "$MODELS_DIR/${model}.json" ]]; then
    printf 'M2 frozen model is missing: %s\n' "$MODELS_DIR/${model}.json" >&2
    exit 78
  fi
done
if [[ ! "$INTERVAL_SEC" =~ ^[1-9][0-9]*$ ]]; then
  printf 'M2 future OOS interval must be a positive integer: %s\n' "$INTERVAL_SEC" >&2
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

if [[ ! -f "$OUTPUT_DIR/m2_future_oos_state_v2.json" ]]; then
  run_child "$BINARY" ten-minute-m2 oos init \
    --markouts "$MARKOUTS" \
    --microstructure "$MICROSTRUCTURE" \
    --models-dir "$MODELS_DIR" \
    --output-dir "$OUTPUT_DIR"
fi

while [[ "$STOP_REQUESTED" == "0" ]]; do
  run_child "$BINARY" ten-minute-m2 oos update --output-dir "$OUTPUT_DIR"
  [[ "$STOP_REQUESTED" == "1" ]] && break

  run_child "$BINARY" ten-minute-m2 oos status --output-dir "$OUTPUT_DIR"
  [[ "$ONCE" == "1" || "$STOP_REQUESTED" == "1" ]] && break

  run_child sleep "$INTERVAL_SEC"
done
