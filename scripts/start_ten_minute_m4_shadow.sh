#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$ROOT_DIR/scripts/lib/single_instance.sh"

BINARY="${TRADING_SYSTEM_BIN_PATH:-${M4_SHADOW_BINARY:-$ROOT_DIR/target/release/trading_system}}"
MODEL="${M4_POST_PAIR_MODEL_PATH:-$ROOT_DIR/artifacts/research_runs/ten_minute_m4_post_pair_v1_20260817/m4_post_pair_research_model_v1.json}"
PHASE_MODELS_DIR="${M4_PHASE_MODELS_DIR:-$ROOT_DIR/logs/ten_minute_m2_future_oos_v2/models}"
PRICING_SAMPLES="${M4_PRICING_SAMPLES_PATH:-$ROOT_DIR/logs/ten_minute_pricing_samples_v4.csv}"
MICROSTRUCTURE="${M4_MICROSTRUCTURE_PATH:-$ROOT_DIR/logs/microstructure_state_samples_v4.csv}"
OUTPUT_DIR="${M4_SHADOW_OUTPUT_DIR:-$ROOT_DIR/logs/ten_minute_m4_post_pair_oos_v1}"
INTERVAL_SEC="${M4_SHADOW_INTERVAL_SEC:-5}"
ONCE="0"
STOP_REQUESTED="0"
CHILD_PID=""
RUNTIME_LOCK_ACQUIRED="0"

usage() {
  printf '%s\n' \
    "Usage: scripts/start_ten_minute_m4_shadow.sh [options]" \
    "" \
    "  --binary PATH             Prebuilt release binary" \
    "  --model PATH              Frozen M4 post-pair research model" \
    "  --phase-models-dir PATH   Frozen M2/M3 phase-model directory" \
    "  --pricing-samples PATH    Raw ten-minute pricing sample stream" \
    "  --microstructure PATH     Raw microstructure sample stream" \
    "  --output-dir PATH         Isolated M4 post-pair shadow directory" \
    "  --interval-sec N          Poll interval in seconds (default: 5)" \
    "  --once                    Initialize if needed, update/status once, exit" \
    "  -h, --help                Show this help" \
    "" \
    "  RESEARCH ONLY · NO TRADE"
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --binary) BINARY="${2:?missing value for --binary}"; shift 2 ;;
    --model) MODEL="${2:?missing value for --model}"; shift 2 ;;
    --phase-models-dir) PHASE_MODELS_DIR="${2:?missing value for --phase-models-dir}"; shift 2 ;;
    --pricing-samples) PRICING_SAMPLES="${2:?missing value for --pricing-samples}"; shift 2 ;;
    --microstructure) MICROSTRUCTURE="${2:?missing value for --microstructure}"; shift 2 ;;
    --output-dir) OUTPUT_DIR="${2:?missing value for --output-dir}"; shift 2 ;;
    --interval-sec) INTERVAL_SEC="${2:?missing value for --interval-sec}"; shift 2 ;;
    --once) ONCE="1"; shift ;;
    -h|--help) usage; exit 0 ;;
    *) printf 'unknown option: %s\n' "$1" >&2; usage >&2; exit 2 ;;
  esac
done

if [[ ! -x "$BINARY" ]]; then
  printf 'M4 shadow release binary is missing or not executable: %s\n' "$BINARY" >&2
  exit 1
fi
if [[ ! -f "$MODEL" ]]; then
  printf 'M4 post-pair research model is missing: %s\n' "$MODEL" >&2
  exit 1
fi
for phase_file in m2_z_only.v2.json m2_z_momentum.v2.json m3_distance_shadow.v2.json; do
  if [[ ! -f "$PHASE_MODELS_DIR/$phase_file" ]]; then
    printf 'M4 phase model is missing: %s\n' "$PHASE_MODELS_DIR/$phase_file" >&2
    exit 1
  fi
done
if [[ ! -f "$PRICING_SAMPLES" ]]; then
  printf 'M4 pricing sample stream is missing: %s\n' "$PRICING_SAMPLES" >&2
  exit 1
fi
if [[ ! -f "$MICROSTRUCTURE" ]]; then
  printf 'M4 microstructure stream is missing: %s\n' "$MICROSTRUCTURE" >&2
  exit 1
fi
if [[ ! "$INTERVAL_SEC" =~ ^[1-9][0-9]*$ ]]; then
  printf 'M4 shadow interval must be a positive integer: %s\n' "$INTERVAL_SEC" >&2
  exit 2
fi

mkdir -p "$OUTPUT_DIR"
RUNTIME_LOCK_DIR="${M4_SHADOW_RUNTIME_LOCK_DIR:-$OUTPUT_DIR/m4_post_pair_shadow_runtime_v1.lock}"
lock_status=0
acquire_single_instance_lock \
  "$RUNTIME_LOCK_DIR" \
  "scripts/start_ten_minute_m4_shadow.sh" || lock_status=$?
if [[ "$lock_status" == "2" ]]; then
  printf 'M4 post-pair shadow already has an owner: %s\n' "$RUNTIME_LOCK_DIR" >&2
  exit 78
fi
if [[ "$lock_status" != "0" ]]; then
  printf 'M4 post-pair shadow lock could not be acquired: %s (status=%s)\n' \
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

run_or_exit_permanent() {
  local status=0
  run_child "$@" || status=$?
  if [[ "$status" == "78" ]]; then
    printf '[M4 shadow] permanent ownership/configuration rejection status=78\n' >&2
    exit 78
  fi
  return "$status"
}

trap release_runtime_lock EXIT
trap request_stop INT TERM

if [[ ! -f "$OUTPUT_DIR/m4_post_pair_shadow_identity_v1.json" ]]; then
  init_status=0
  run_or_exit_permanent "$BINARY" ten-minute-m4 shadow init \
    --model "$MODEL" \
    --phase-models-dir "$PHASE_MODELS_DIR" \
    --pricing-samples "$PRICING_SAMPLES" \
    --microstructure "$MICROSTRUCTURE" \
    --output-dir "$OUTPUT_DIR" || init_status=$?
  if [[ "$init_status" != "0" ]]; then
    printf '[M4 shadow] initialization failed status=%s\n' "$init_status" >&2
    exit "$init_status"
  fi
fi

while [[ "$STOP_REQUESTED" == "0" ]]; do
  update_status=0
  run_or_exit_permanent "$BINARY" ten-minute-m4 shadow update \
    --output-dir "$OUTPUT_DIR" || update_status=$?
  [[ "$STOP_REQUESTED" == "1" ]] && break
  if [[ "$update_status" != "0" ]]; then
    printf '[M4 shadow] update failed status=%s; retrying\n' "$update_status" >&2
    if [[ "$ONCE" == "1" ]]; then
      exit "$update_status"
    fi
  else
    status_result=0
    run_or_exit_permanent "$BINARY" ten-minute-m4 shadow status \
      --output-dir "$OUTPUT_DIR" || status_result=$?
    [[ "$STOP_REQUESTED" == "1" ]] && break
    if [[ "$status_result" != "0" ]]; then
      printf '[M4 shadow] status failed status=%s; retrying\n' "$status_result" >&2
      if [[ "$ONCE" == "1" ]]; then
        exit "$status_result"
      fi
    fi
  fi
  [[ "$ONCE" == "1" ]] && break
  run_child sleep "$INTERVAL_SEC" || true
done
