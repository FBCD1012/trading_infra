#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

RUNTIME_ROOT="${TRADING_RUNTIME_ROOT:-/Users/dongqing/trading_system}"
BINARY="${PATH_RISK_V2_OOS_BINARY:-$ROOT_DIR/target/release/trading_research}"
CANDIDATE_DIR="${PATH_RISK_V2_OOS_CANDIDATE_DIR:-$RUNTIME_ROOT/artifacts/research_runs/ten_minute_path_risk_v2_coverage_pretrain_20260824_v2}"
FEATURE_TAPE="${PATH_RISK_V2_OOS_FEATURE_TAPE:-$RUNTIME_ROOT/logs/path_risk_v2_feature_tape_v1.csv}"
SETTLEMENT_TAPE="${PATH_RISK_V2_OOS_SETTLEMENT_TAPE:-$RUNTIME_ROOT/logs/path_risk_v2_settlement_tape_v1.csv}"
OUTPUT_DIR="${PATH_RISK_V2_OOS_OUTPUT_DIR:-$RUNTIME_ROOT/logs/ten_minute_path_risk_v2_future_oos_v1}"
INTERVAL_SEC="${PATH_RISK_V2_OOS_INTERVAL_SEC:-15}"

OOS_PID=""

usage() {
  printf '%s\n' \
    "Usage: scripts/start_path_risk_v2_live_oos.sh [options]" \
    "" \
    "  --binary PATH          Prebuilt trading_research release binary" \
    "  --candidate-dir PATH   Historically eligible frozen V2 candidate" \
    "  --feature-tape PATH    Live causal Path Risk V2 feature tape" \
    "  --settlement-tape PATH Live Path Risk V2 settlement tape" \
    "  --output-dir PATH      Dedicated Future OOS directory" \
    "  --interval-sec N       OOS polling interval (default: 15)" \
    "  -h, --help             Show this help"
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --binary) BINARY="${2:?missing value for --binary}"; shift 2 ;;
    --candidate-dir) CANDIDATE_DIR="${2:?missing value for --candidate-dir}"; shift 2 ;;
    --feature-tape) FEATURE_TAPE="${2:?missing value for --feature-tape}"; shift 2 ;;
    --settlement-tape) SETTLEMENT_TAPE="${2:?missing value for --settlement-tape}"; shift 2 ;;
    --output-dir) OUTPUT_DIR="${2:?missing value for --output-dir}"; shift 2 ;;
    --interval-sec) INTERVAL_SEC="${2:?missing value for --interval-sec}"; shift 2 ;;
    -h|--help) usage; exit 0 ;;
    *) printf 'unknown option: %s\n' "$1" >&2; usage >&2; exit 2 ;;
  esac
done

if [[ ! "$INTERVAL_SEC" =~ ^[1-9][0-9]*$ ]]; then
  printf 'Path Risk V2 Future OOS interval must be a positive integer: %s\n' "$INTERVAL_SEC" >&2
  exit 2
fi

cleanup() {
  local status=$?
  trap - EXIT INT TERM
  if [[ -n "$OOS_PID" ]]; then
    kill "$OOS_PID" 2>/dev/null || true
    wait "$OOS_PID" 2>/dev/null || true
  fi
  exit "$status"
}

stop_from_signal() {
  exit 130
}

trap cleanup EXIT
trap stop_from_signal INT TERM

if [[ ! -f "$FEATURE_TAPE" ]]; then
  printf '[警告] Path Risk V2 特征带不存在；本脚本不会启动数据生产者 · %s\n' \
    "$FEATURE_TAPE" >&2
fi
if [[ ! -f "$SETTLEMENT_TAPE" ]]; then
  printf '[警告] Path Risk V2 结算带不存在；本脚本不会启动数据生产者 · %s\n' \
    "$SETTLEMENT_TAPE" >&2
fi

printf '[启动] Path Risk V2 Future OOS · RESEARCH ONLY · NO TRADE\n'
bash "$ROOT_DIR/scripts/start_ten_minute_path_risk_v2_future_oos.sh" \
  --binary "$BINARY" \
  --candidate-dir "$CANDIDATE_DIR" \
  --feature-tape "$FEATURE_TAPE" \
  --settlement-tape "$SETTLEMENT_TAPE" \
  --output-dir "$OUTPUT_DIR" \
  --interval-sec "$INTERVAL_SEC" &
OOS_PID=$!

set +e
wait "$OOS_PID"
status=$?
set -e
OOS_PID=""
exit "$status"
