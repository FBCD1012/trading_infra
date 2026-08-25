#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$ROOT_DIR/scripts/lib/process_tree.sh"

RUNTIME_ROOT="${TRADING_RUNTIME_ROOT:-/Users/dongqing/trading_system}"
CONFIG_PATH="${CONFIG_PATH:-$ROOT_DIR/config.yaml}"
BIN_ADDR="${BIND_ADDR:-127.0.0.1:8787}"
LIQUIDITY_BINARY="${PATH_RISK_V2_LIQUIDITY_BINARY:-$ROOT_DIR/target/release/trading_system}"
LIQUIDITY_INTERVAL_MS="${PATH_RISK_V2_LIQUIDITY_INTERVAL_MS:-500}"
STARTUP_TIMEOUT_SEC="${PATH_RISK_V2_STARTUP_TIMEOUT_SEC:-90}"
BINARY="${PATH_RISK_V2_OOS_BINARY:-$ROOT_DIR/target/release/trading_research}"
CANDIDATE_DIR="${PATH_RISK_V2_OOS_CANDIDATE_DIR:-$RUNTIME_ROOT/artifacts/research_runs/ten_minute_path_risk_v2_coverage_pretrain_20260824_v2}"
FEATURE_TAPE="${PATH_RISK_V2_OOS_FEATURE_TAPE:-$RUNTIME_ROOT/logs/path_risk_v2_feature_tape_v1.csv}"
SETTLEMENT_TAPE="${PATH_RISK_V2_OOS_SETTLEMENT_TAPE:-$RUNTIME_ROOT/logs/path_risk_v2_settlement_tape_v1.csv}"
OUTPUT_DIR="${PATH_RISK_V2_OOS_OUTPUT_DIR:-$RUNTIME_ROOT/logs/ten_minute_path_risk_v2_future_oos_v1}"
INTERVAL_SEC="${PATH_RISK_V2_OOS_INTERVAL_SEC:-15}"

FEATURE_PRODUCER_PID=""
FEATURE_PRODUCER_OWNED="0"
OOS_PID=""

usage() {
  printf '%s\n' \
    "Usage: scripts/start_path_risk_v2_live_oos.sh [options]" \
    "" \
    "  --config PATH          Liquidity config with Path Risk V2 tape enabled" \
    "  --bind ADDR            Minimal Liquidity bind address (default: 127.0.0.1:8787)" \
    "  --liquidity-binary PATH Prebuilt trading_system release binary" \
    "  --liquidity-interval-ms N Liquidity refresh interval (default: 500)" \
    "  --startup-timeout-sec N Liquidity readiness timeout (default: 90)" \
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
    --config) CONFIG_PATH="${2:?missing value for --config}"; shift 2 ;;
    --bind) BIN_ADDR="${2:?missing value for --bind}"; shift 2 ;;
    --liquidity-binary) LIQUIDITY_BINARY="${2:?missing value for --liquidity-binary}"; shift 2 ;;
    --liquidity-interval-ms) LIQUIDITY_INTERVAL_MS="${2:?missing value for --liquidity-interval-ms}"; shift 2 ;;
    --startup-timeout-sec) STARTUP_TIMEOUT_SEC="${2:?missing value for --startup-timeout-sec}"; shift 2 ;;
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

if [[ ! "$INTERVAL_SEC" =~ ^[1-9][0-9]*$ \
  || ! "$LIQUIDITY_INTERVAL_MS" =~ ^[1-9][0-9]*$ \
  || ! "$STARTUP_TIMEOUT_SEC" =~ ^[1-9][0-9]*$ ]]; then
  printf 'Path Risk V2 intervals and startup timeout must be positive integers\n' >&2
  exit 2
fi

cleanup() {
  local status=$?
  trap - EXIT INT TERM
  if [[ -n "$OOS_PID" ]]; then
    stop_process_tree "$OOS_PID" 5
  fi
  if [[ "$FEATURE_PRODUCER_OWNED" == "1" && -n "$FEATURE_PRODUCER_PID" ]]; then
    stop_process_tree "$FEATURE_PRODUCER_PID" 40
  fi
  exit "$status"
}

stop_from_signal() {
  exit 130
}

trap cleanup EXIT
trap stop_from_signal INT TERM

if [[ ! -f "$CONFIG_PATH" ]]; then
  printf 'Path Risk V2 Liquidity config is missing: %s\n' "$CONFIG_PATH" >&2
  exit 78
fi
if ! awk '
  /^liquidity:/ { in_liquidity=1; next }
  in_liquidity && /^[^[:space:]]/ { exit }
  in_liquidity && /^[[:space:]]+path_risk_v2_feature_tape_enabled:[[:space:]]*true([[:space:]]*(#.*)?)?$/ { enabled=1 }
  END { exit(enabled ? 0 : 1) }
' "$CONFIG_PATH"; then
  printf 'Path Risk V2 feature tape must be enabled in config: %s\n' "$CONFIG_PATH" >&2
  exit 78
fi

HEALTH_URL="http://${BIN_ADDR}/v1/liquidity/health"
FEATURE_PRODUCER_LOG="${OUTPUT_DIR}.liquidity.log"

health_ready() {
  curl --silent --show-error --fail --max-time 3 "$HEALTH_URL" >/dev/null 2>&1
}

if health_ready; then
  printf '[复用] Path Risk V2 最小特征生产器已就绪 · %s\n' "$HEALTH_URL"
else
  if [[ ! -x "$LIQUIDITY_BINARY" ]]; then
    printf 'Path Risk V2 Liquidity binary is missing or not executable: %s\n' \
      "$LIQUIDITY_BINARY" >&2
    exit 78
  fi
  mkdir -p "$(dirname "$FEATURE_PRODUCER_LOG")"
  printf '[启动] Path Risk V2 最小特征生产器 · Binance/Liquidity ONLY · %s\n' \
    "$BIN_ADDR"
  TRADING_RUNTIME_ROOT="$RUNTIME_ROOT" \
    "$LIQUIDITY_BINARY" liquidity-serve \
      --config "$CONFIG_PATH" \
      --bind "$BIN_ADDR" \
      --interval-ms "$LIQUIDITY_INTERVAL_MS" \
      >"$FEATURE_PRODUCER_LOG" 2>&1 &
  FEATURE_PRODUCER_PID=$!
  FEATURE_PRODUCER_OWNED="1"

  waited=0
  while ! health_ready; do
    if ! process_is_running "$FEATURE_PRODUCER_PID"; then
      printf 'Path Risk V2 minimal feature producer exited before ready\n' >&2
      tail -n 30 "$FEATURE_PRODUCER_LOG" >&2 || true
      exit 1
    fi
    if ((waited >= STARTUP_TIMEOUT_SEC)); then
      printf 'Path Risk V2 feature producer timed out after %ss: %s\n' \
        "$STARTUP_TIMEOUT_SEC" "$HEALTH_URL" >&2
      exit 1
    fi
    sleep 1
    waited=$((waited + 1))
  done
  printf '[就绪] Path Risk V2 正在生成特征与结算带 · 600秒波动率预热中\n'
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
