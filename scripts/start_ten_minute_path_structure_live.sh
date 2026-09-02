#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$ROOT_DIR/scripts/lib/process_tree.sh"

RUNTIME_ROOT="${TRADING_RUNTIME_ROOT:-/Users/dongqing/trading_system}"
CONFIG_PATH="${CONFIG_PATH:-$ROOT_DIR/config.yaml}"
BIND_ADDR="${BIND_ADDR:-127.0.0.1:8787}"
LIQUIDITY_BINARY="${PATH_STRUCTURE_LIQUIDITY_BINARY:-$RUNTIME_ROOT/target/release/trading_system}"
RESEARCH_BINARY="${PATH_STRUCTURE_RESEARCH_BINARY:-$RUNTIME_ROOT/target/release/trading_research}"
COLLECTOR_BINARY="${PATH_STRUCTURE_BINARY:-$RUNTIME_ROOT/target/release/ten_minute_path_structure_oos}"
PATH_STATE="${PATH_STRUCTURE_PATH_STATE:-$RUNTIME_ROOT/logs/ten_minute_path_risk_v2_raw_future_oos_v2/path_risk_v2_future_oos_state_v2.json}"
OUTPUT_DIR="${PATH_STRUCTURE_OUTPUT_DIR:-$RUNTIME_ROOT/logs/ten_minute_path_structure_future_oos_v1}"
UPSTREAM_LOG="${PATH_STRUCTURE_UPSTREAM_LOG:-$RUNTIME_ROOT/logs/ten_minute_path_structure_upstream.log}"
STARTUP_TIMEOUT_SEC="${PATH_STRUCTURE_STARTUP_TIMEOUT_SEC:-180}"

UPSTREAM_PID=""
COLLECTOR_PID=""

usage() {
  printf '%s\n' \
    "Usage: scripts/start_ten_minute_path_structure_live.sh [options]" \
    "" \
    "One command owns Liquidity + Path Risk V2 RAW + Path Structure V1." \
    "Ctrl-C stops every owned process." \
    "" \
    "  --config PATH             Liquidity configuration" \
    "  --bind ADDR               Liquidity bind address (default: 127.0.0.1:8787)" \
    "  --liquidity-binary PATH   trading_system release binary" \
    "  --research-binary PATH    trading_research release binary" \
    "  --collector-binary PATH   Path Structure release binary" \
    "  --path-state PATH         Path Risk V2 RAW state" \
    "  --output-dir PATH         Path Structure output directory" \
    "  --upstream-log PATH       Hidden upstream lifecycle log" \
    "  --startup-timeout-sec N   Readiness timeout (default: 180)" \
    "  -h, --help                Show this help"
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --config) CONFIG_PATH="${2:?missing value for --config}"; shift 2 ;;
    --bind) BIND_ADDR="${2:?missing value for --bind}"; shift 2 ;;
    --liquidity-binary) LIQUIDITY_BINARY="${2:?missing value for --liquidity-binary}"; shift 2 ;;
    --research-binary) RESEARCH_BINARY="${2:?missing value for --research-binary}"; shift 2 ;;
    --collector-binary) COLLECTOR_BINARY="${2:?missing value for --collector-binary}"; shift 2 ;;
    --path-state) PATH_STATE="${2:?missing value for --path-state}"; shift 2 ;;
    --output-dir) OUTPUT_DIR="${2:?missing value for --output-dir}"; shift 2 ;;
    --upstream-log) UPSTREAM_LOG="${2:?missing value for --upstream-log}"; shift 2 ;;
    --startup-timeout-sec) STARTUP_TIMEOUT_SEC="${2:?missing value for --startup-timeout-sec}"; shift 2 ;;
    -h|--help) usage; exit 0 ;;
    *) printf 'unknown option: %s\n' "$1" >&2; usage >&2; exit 2 ;;
  esac
done

[[ "$STARTUP_TIMEOUT_SEC" =~ ^[1-9][0-9]*$ ]] || {
  printf 'startup-timeout-sec must be a positive integer\n' >&2
  exit 2
}
[[ -f "$CONFIG_PATH" ]] || { printf 'config is missing: %s\n' "$CONFIG_PATH" >&2; exit 78; }
[[ -x "$LIQUIDITY_BINARY" ]] || { printf 'Liquidity binary is missing: %s\n' "$LIQUIDITY_BINARY" >&2; exit 78; }
[[ -x "$RESEARCH_BINARY" ]] || { printf 'research binary is missing: %s\n' "$RESEARCH_BINARY" >&2; exit 78; }
[[ -x "$COLLECTOR_BINARY" ]] || { printf 'Path Structure binary is missing: %s\n' "$COLLECTOR_BINARY" >&2; exit 78; }

cleanup() {
  local status=$?
  begin_process_cleanup
  arm_force_cleanup_on_second_signal "$COLLECTOR_PID" "$UPSTREAM_PID"
  if [[ -n "$COLLECTOR_PID" ]]; then
    stop_process_tree "$COLLECTOR_PID" 5
  fi
  if [[ -n "$UPSTREAM_PID" ]]; then
    stop_process_tree "$UPSTREAM_PID" 45
  fi
  exit "$status"
}

stop_from_signal() {
  exit 130
}

trap cleanup EXIT
trap stop_from_signal INT TERM HUP

mkdir -p "$(dirname "$UPSTREAM_LOG")"
printf '[启动] Path Structure 最小上游 · Liquidity + Path Risk V2 RAW\n'
TRADING_RUNTIME_ROOT="$RUNTIME_ROOT" \
  bash "$ROOT_DIR/scripts/start_path_risk_v2_raw_oos.sh" \
    --config "$CONFIG_PATH" \
    --bind "$BIND_ADDR" \
    --liquidity-binary "$LIQUIDITY_BINARY" \
    --binary "$RESEARCH_BINARY" \
    >"$UPSTREAM_LOG" 2>&1 &
UPSTREAM_PID=$!

HEALTH_URL="http://${BIND_ADDR}/v1/liquidity/health"

liquidity_execution_ready() {
  local health
  health="$(curl --silent --show-error --fail --max-time 3 "$HEALTH_URL" 2>/dev/null)" \
    || return 1
  [[ "$health" == *'"high_confidence_ready":true'* \
    && "$health" == *'"latest_orderbook_status":"Ready"'* \
    && "$health" == *'"latest_execution_grade":true'* ]]
}

waited=0
while :; do
  if ! process_is_running "$UPSTREAM_PID"; then
    printf '[失败] Path Structure 上游提前退出，查看 %s\n' "$UPSTREAM_LOG" >&2
    tail -n 30 "$UPSTREAM_LOG" >&2 || true
    exit 1
  fi
  if liquidity_execution_ready && [[ -f "$PATH_STATE" ]]; then
    break
  fi
  if ((waited >= STARTUP_TIMEOUT_SEC)); then
    printf '[失败] Path Structure 上游在 %ss 内未就绪，查看 %s\n' \
      "$STARTUP_TIMEOUT_SEC" "$UPSTREAM_LOG" >&2
    exit 1
  fi
  if ((waited == 0 || waited % 10 == 0)); then
    printf '[预热] 等待 Liquidity 与 Path Risk 就绪 · %ss/%ss\n' \
      "$waited" "$STARTUP_TIMEOUT_SEC"
  fi
  sleep 1
  waited=$((waited + 1))
done

printf '[就绪] Path Structure 最小上游已就绪\n'
TRADING_RUNTIME_ROOT="$RUNTIME_ROOT" \
PATH_STRUCTURE_BINARY="$COLLECTOR_BINARY" \
PATH_STRUCTURE_LIQUIDITY_URL="http://${BIND_ADDR}/v1/liquidity/snapshot" \
PATH_STRUCTURE_PATH_STATE="$PATH_STATE" \
PATH_STRUCTURE_OUTPUT_DIR="$OUTPUT_DIR" \
  bash "$ROOT_DIR/scripts/start_ten_minute_path_structure_oos.sh" &
COLLECTOR_PID=$!

status=0
while process_is_running "$COLLECTOR_PID"; do
  if ! process_is_running "$UPSTREAM_PID"; then
    printf '[失败] Path Structure 上游运行中退出，查看 %s\n' "$UPSTREAM_LOG" >&2
    status=1
    break
  fi
  sleep 1
done

if process_is_running "$COLLECTOR_PID"; then
  stop_process_tree "$COLLECTOR_PID" 5
else
  set +e
  wait "$COLLECTOR_PID"
  status=$?
  set -e
fi
COLLECTOR_PID=""
exit "$status"
