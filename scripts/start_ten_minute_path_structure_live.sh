#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$ROOT_DIR/scripts/lib/process_tree.sh"
RUNTIME_ROOT="${TRADING_RUNTIME_ROOT:-/Users/dongqing/trading_system}"
CONFIG_PATH="${CONFIG_PATH:-$ROOT_DIR/config.yaml}"
BIND_ADDR="${BIND_ADDR:-127.0.0.1:8787}"
LIQUIDITY_BINARY="${PATH_STRUCTURE_LIQUIDITY_BINARY:-$RUNTIME_ROOT/target/release/trading_system}"
COLLECTOR_BINARY="${PATH_STRUCTURE_BINARY:-$RUNTIME_ROOT/target/release/ten_minute_path_structure_raw_oos}"
GATEWAY_BINARY="${BINANCE_REST_GATEWAY_BINARY:-$RUNTIME_ROOT/target/release/binance_rest_gateway}"
GATEWAY_BIND="${BINANCE_REST_GATEWAY_BIND:-127.0.0.1:18787}"
GATEWAY_LOG="${BINANCE_REST_GATEWAY_LOG:-$RUNTIME_ROOT/logs/binance_rest_gateway.log}"
OUTPUT_DIR="${PATH_STRUCTURE_OUTPUT_DIR:-$RUNTIME_ROOT/logs/ten_minute_path_structure_raw_future_oos_v2}"
UPSTREAM_LOG="${PATH_STRUCTURE_UPSTREAM_LOG:-$RUNTIME_ROOT/logs/ten_minute_path_structure_raw_upstream.log}"
STARTUP_TIMEOUT_SEC="${PATH_STRUCTURE_STARTUP_TIMEOUT_SEC:-180}"
GATEWAY_PID=""; GATEWAY_OWNED=0; LIQUIDITY_PID=""; LIQUIDITY_OWNED=0; COLLECTOR_PID=""

usage() {
  printf '%s\n' \
    "Usage: scripts/start_ten_minute_path_structure_live.sh [options]" "" \
    "One command owns Liquidity + Wall V2 + Path Structure RAW V2." \
    "Ctrl-C stops every owned process." "" \
    "  --config PATH" "  --bind ADDR" "  --gateway-bind ADDR" "  --gateway-binary PATH" \
    "  --liquidity-binary PATH" \
    "  --collector-binary PATH" "  --output-dir PATH" "  --upstream-log PATH" \
    "  --startup-timeout-sec N" "  -h, --help"
}
while [[ $# -gt 0 ]]; do
  case "$1" in
    --config) CONFIG_PATH="${2:?missing value}"; shift 2 ;;
    --bind) BIND_ADDR="${2:?missing value}"; shift 2 ;;
    --gateway-bind) GATEWAY_BIND="${2:?missing value}"; shift 2 ;;
    --gateway-binary) GATEWAY_BINARY="${2:?missing value}"; shift 2 ;;
    --liquidity-binary) LIQUIDITY_BINARY="${2:?missing value}"; shift 2 ;;
    --collector-binary) COLLECTOR_BINARY="${2:?missing value}"; shift 2 ;;
    --output-dir) OUTPUT_DIR="${2:?missing value}"; shift 2 ;;
    --upstream-log) UPSTREAM_LOG="${2:?missing value}"; shift 2 ;;
    --startup-timeout-sec) STARTUP_TIMEOUT_SEC="${2:?missing value}"; shift 2 ;;
    -h|--help) usage; exit 0 ;;
    *) printf 'unknown option: %s\n' "$1" >&2; usage >&2; exit 2 ;;
  esac
done
[[ -f "$CONFIG_PATH" ]] || { printf 'config is missing: %s\n' "$CONFIG_PATH" >&2; exit 78; }
[[ -x "$LIQUIDITY_BINARY" ]] || { printf 'Liquidity binary is missing: %s\n' "$LIQUIDITY_BINARY" >&2; exit 78; }
[[ -x "$COLLECTOR_BINARY" ]] || { printf 'raw path binary is missing: %s\n' "$COLLECTOR_BINARY" >&2; exit 78; }
[[ -x "$GATEWAY_BINARY" ]] || { printf 'REST gateway binary is missing: %s\n' "$GATEWAY_BINARY" >&2; exit 78; }
GATEWAY_PROXY_URL="${BINANCE_REST_PROXY_URL:-}"
if [[ -z "$GATEWAY_PROXY_URL" ]]; then
  GATEWAY_PROXY_URL="$(awk '$1 == "binance_proxy_url:" { print $2; exit }' "$CONFIG_PATH")"
  GATEWAY_PROXY_URL="${GATEWAY_PROXY_URL%\"}"; GATEWAY_PROXY_URL="${GATEWAY_PROXY_URL#\"}"
  GATEWAY_PROXY_URL="${GATEWAY_PROXY_URL%\'}"; GATEWAY_PROXY_URL="${GATEWAY_PROXY_URL#\'}"
fi

cleanup() {
  local status=$?
  begin_process_cleanup
  arm_force_cleanup_on_second_signal "$COLLECTOR_PID" "${LIQUIDITY_PID:-}" "${GATEWAY_PID:-}"
  [[ -z "$COLLECTOR_PID" ]] || stop_process_tree "$COLLECTOR_PID" 5
  if ((LIQUIDITY_OWNED == 1)) && [[ -n "$LIQUIDITY_PID" ]]; then stop_process_tree "$LIQUIDITY_PID" 45; fi
  if ((GATEWAY_OWNED == 1)) && [[ -n "$GATEWAY_PID" ]]; then stop_process_tree "$GATEWAY_PID" 5; fi
  exit "$status"
}
trap cleanup EXIT
trap 'exit 130' INT TERM HUP
GATEWAY_URL="http://${GATEWAY_BIND}"
gateway_ready() {
  curl --silent --show-error --fail --max-time 3 "$GATEWAY_URL/v1/health" 2>/dev/null \
    | grep -q '"protocol":"binance-rest-gateway-v1"'
}
if gateway_ready; then
  printf '[复用] Binance REST共享网关已就绪\n'
else
  mkdir -p "$(dirname "$GATEWAY_LOG")"
  TRADING_RUNTIME_ROOT="$RUNTIME_ROOT" \
    BINANCE_REST_GATEWAY_BINARY="$GATEWAY_BINARY" \
    BINANCE_REST_GATEWAY_BIND="$GATEWAY_BIND" \
    BINANCE_REST_PROXY_URL="$GATEWAY_PROXY_URL" \
    bash "$ROOT_DIR/scripts/start_binance_rest_gateway.sh" >"$GATEWAY_LOG" 2>&1 &
  GATEWAY_PID=$!; GATEWAY_OWNED=1
  waited=0
  until gateway_ready; do
    process_is_running "$GATEWAY_PID" || { tail -n 30 "$GATEWAY_LOG" >&2 || true; exit 1; }
    ((waited < STARTUP_TIMEOUT_SEC)) || { printf '[失败] Binance REST共享网关启动超时\n' >&2; exit 1; }
    sleep 1; waited=$((waited + 1))
  done
  printf '[就绪] Binance REST共享网关 · %s\n' "$GATEWAY_URL"
fi
HEALTH_URL="http://${BIND_ADDR}/v1/liquidity/health"
health_ready() {
  local health
  health="$(curl --silent --show-error --fail --max-time 3 "$HEALTH_URL" 2>/dev/null)" || return 1
  [[ "$health" == *'"high_confidence_ready":true'* && "$health" == *'"latest_orderbook_status":"Ready"'* && "$health" == *'"latest_execution_grade":true'* ]]
}
if health_ready; then
  printf '[复用] Liquidity + Wall V2 最小事实源已就绪\n'
else
  mkdir -p "$(dirname "$UPSTREAM_LOG")"
  TRADING_RUNTIME_ROOT="$RUNTIME_ROOT" BINANCE_REST_GATEWAY_URL="$GATEWAY_URL" \
    "$LIQUIDITY_BINARY" liquidity-serve \
    --config "$CONFIG_PATH" --bind "$BIND_ADDR" --interval-ms 500 >"$UPSTREAM_LOG" 2>&1 &
  LIQUIDITY_PID=$!; LIQUIDITY_OWNED=1
  printf '[启动] Liquidity + Wall V2 最小事实源 · pid=%s\n' "$LIQUIDITY_PID"
  waited=0
  until health_ready; do
    process_is_running "$LIQUIDITY_PID" || { tail -n 30 "$UPSTREAM_LOG" >&2 || true; exit 1; }
    ((waited < STARTUP_TIMEOUT_SEC)) || { printf '[失败] Liquidity预热超时\n' >&2; exit 1; }
    if ((waited == 0 || waited % 10 == 0)); then printf '[预热] 等待盘口事实达到 execution-grade · %ss/%ss\n' "$waited" "$STARTUP_TIMEOUT_SEC"; fi
    sleep 1; waited=$((waited + 1))
  done
fi
printf '[就绪] 真实路径与墙事实源已就绪\n'
PATH_STRUCTURE_BINARY="$COLLECTOR_BINARY" \
PATH_STRUCTURE_LIQUIDITY_URL="http://${BIND_ADDR}/v1/liquidity/snapshot" \
PATH_STRUCTURE_OUTPUT_DIR="$OUTPUT_DIR" \
  bash "$ROOT_DIR/scripts/start_ten_minute_path_structure_raw_oos.sh" &
COLLECTOR_PID=$!
status=0
while process_is_running "$COLLECTOR_PID"; do
  if ((LIQUIDITY_OWNED == 1)) && ! process_is_running "$LIQUIDITY_PID"; then
    printf '[失败] Liquidity运行中退出，查看 %s\n' "$UPSTREAM_LOG" >&2; status=1; break
  fi
  if ((GATEWAY_OWNED == 1)) && ! process_is_running "$GATEWAY_PID"; then
    printf '[失败] Binance REST共享网关运行中退出，查看 %s\n' "$GATEWAY_LOG" >&2; status=1; break
  fi
  sleep 1
done
if process_is_running "$COLLECTOR_PID"; then stop_process_tree "$COLLECTOR_PID" 5; else wait "$COLLECTOR_PID" || status=$?; fi
COLLECTOR_PID=""
exit "$status"
