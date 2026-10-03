#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$ROOT_DIR/scripts/lib/process_tree.sh"
source "$ROOT_DIR/scripts/lib/binance_rest_gateway.sh"
RUNTIME_ROOT="${TRADING_RUNTIME_ROOT:-/Users/dongqing/trading_system}"
export TRADING_RUNTIME_ROOT="$RUNTIME_ROOT"
ARTIFACT="${FIXED_JOINT_ARTIFACT:-$RUNTIME_ROOT/artifacts/research_runs/fixed_direction_path_joint_vision_20260917_01/model.json}"
WALL_CANDIDATE="${FIXED_JOINT_WALL_CANDIDATE:-}"
CONFIG_PATH="${CONFIG_PATH:-$ROOT_DIR/config.yaml}"
BIND_ADDR="${BIND_ADDR:-127.0.0.1:8787}"
LIQUIDITY_BINARY="${FIXED_JOINT_LIQUIDITY_BINARY:-$RUNTIME_ROOT/target/release/trading_system}"
COLLECTOR_BINARY="${FIXED_JOINT_BINARY:-$RUNTIME_ROOT/target/release/fixed_joint_probability_oos}"
GATEWAY_BINARY="${BINANCE_REST_GATEWAY_BINARY:-$RUNTIME_ROOT/target/release/binance_rest_gateway}"
GATEWAY_BIND="${BINANCE_REST_GATEWAY_BIND:-127.0.0.1:18787}"
OUTPUT_DIR="${FIXED_JOINT_OUTPUT_DIR:-$RUNTIME_ROOT/logs/fixed_joint_future_oos_v2}"
UPSTREAM_LOG="${FIXED_JOINT_UPSTREAM_LOG:-$RUNTIME_ROOT/logs/fixed_joint_upstream.log}"
STARTUP_TIMEOUT_SEC="${FIXED_JOINT_STARTUP_TIMEOUT_SEC:-180}"
GATEWAY_PID=""; GATEWAY_OWNED=0; LIQUIDITY_PID=""; LIQUIDITY_OWNED=0; COLLECTOR_PID=""
export TRADING_SESSION_ID="${TRADING_SESSION_ID:-fixed-joint-$(date -u +%Y%m%dT%H%M%SZ)-$$-${RANDOM}}"
export TRADING_OBSERVABILITY_TERMINAL=0

usage() {
  printf '%s\n' \
    "Usage: scripts/start_fixed_joint_probability_live.sh [options]" "" \
    "One command owns Liquidity + Wall V2 + Frozen Interaction Joint OOS." \
    "Ctrl-C stops every owned process." "" \
    "  --artifact PATH" "  --wall-candidate PATH" "  --config PATH" "  --bind ADDR" "  --gateway-bind ADDR" "  --gateway-binary PATH" \
    "  --liquidity-binary PATH" \
    "  --collector-binary PATH" "  --output-dir PATH" "  --upstream-log PATH" \
    "  --startup-timeout-sec N" "  -h, --help"
}
while [[ $# -gt 0 ]]; do
  case "$1" in
    --artifact) ARTIFACT="${2:?missing value}"; shift 2 ;;
    --wall-candidate) WALL_CANDIDATE="${2:?missing value}"; shift 2 ;;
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
[[ "$STARTUP_TIMEOUT_SEC" =~ ^[1-9][0-9]*$ ]] || { printf 'startup timeout must be positive\n' >&2; exit 2; }
[[ -f "$CONFIG_PATH" ]] || { printf 'config is missing: %s\n' "$CONFIG_PATH" >&2; exit 78; }
[[ -x "$LIQUIDITY_BINARY" ]] || { printf 'Liquidity binary is missing: %s\n' "$LIQUIDITY_BINARY" >&2; exit 78; }
[[ -x "$COLLECTOR_BINARY" ]] || { printf 'fixed joint binary is missing: %s\n' "$COLLECTOR_BINARY" >&2; exit 78; }

cleanup() {
  local status=$?
  begin_process_cleanup
  arm_force_cleanup_on_second_signal "$COLLECTOR_PID" "${LIQUIDITY_PID:-}" "${GATEWAY_PID:-}"
  [[ -z "$COLLECTOR_PID" ]] || stop_process_tree "$COLLECTOR_PID" 5
  if ((LIQUIDITY_OWNED == 1)) && [[ -n "$LIQUIDITY_PID" ]]; then stop_process_tree "$LIQUIDITY_PID" 45; fi
  binance_rest_gateway_stop_owned
  exit "$status"
}
trap cleanup EXIT
trap 'exit 130' INT TERM HUP
[[ -f "$ARTIFACT" ]] || { printf 'joint artifact is missing: %s\n' "$ARTIFACT" >&2; exit 78; }
run_collector() {
  if [[ -n "$WALL_CANDIDATE" ]]; then
    "$COLLECTOR_BINARY" --wall-candidate "$WALL_CANDIDATE" --wall-url "http://${BIND_ADDR}/v2/liquidity/snapshot" "$@"
  else
    "$COLLECTOR_BINARY" "$@"
  fi
}
run_collector --artifact "$ARTIFACT" --output-dir "$OUTPUT_DIR" --validate-only
BINANCE_REST_GATEWAY_BINARY="$GATEWAY_BINARY"
BINANCE_REST_GATEWAY_BIND="$GATEWAY_BIND"
gateway_status=0
binance_rest_gateway_wait_ready "$CONFIG_PATH" "$STARTUP_TIMEOUT_SEC" || gateway_status=$?
[[ "$gateway_status" == "0" ]] || exit "$gateway_status"
GATEWAY_URL="$BINANCE_REST_GATEWAY_URL"
GATEWAY_PID="$BINANCE_REST_GATEWAY_PID"; GATEWAY_OWNED="$BINANCE_REST_GATEWAY_OWNED"
printf '[就绪] Binance REST共享网关 · %s\n' "$GATEWAY_URL"
SNAPSHOT_URL="http://${BIND_ADDR}/v1/liquidity/snapshot"
command -v python3 >/dev/null || { printf '[失败] 研究输入校验需要 python3\n' >&2; exit 78; }
# 0: ready; 1: unreachable; 2: compatible but warming/stale; 78: incompatible.
# Depth/bookTicker execution readiness is deliberately not a trade-model gate.
research_ready() {
  local body
  body="$(curl --silent --show-error --max-time 3 "$SNAPSHOT_URL" 2>/dev/null)" || return 1
  printf '%s' "$body" | python3 -c '
import sys,json,time,datetime,math
def millis(value):
    return int(datetime.datetime.fromisoformat(value.replace("Z","+00:00")).timestamp()*1000)
try:
    b=json.load(sys.stdin);t=b.get("agg_trade_transport")
    if b.get("schema_version")!="v1" or b.get("symbol")!="BTCUSDT" or not isinstance(t,dict) or t.get("schema_version")!="agg_trade_transport.v1":
        sys.exit(78)
    now=int(time.time()*1000)
    ready=0<=now-millis(b["generated_at"])<=2000 and 0<=now-t["observed_at_ms"]<=2000 and t["connected"] is True and t["outage_started_ms"] is None and isinstance(t["connected_at_ms"],int) and t["connected_at_ms"]<=t["observed_at_ms"]
    trades=b["snapshot"]["recent_agg_trades"]
    if not trades: sys.exit(2)
    last=trades[-1];price=float(last["price"])
    ready=ready and 0<=now-millis(last["ts"])<=3000 and math.isfinite(price) and price>0 and isinstance(last.get("aggregate_trade_id"),int)
    sys.exit(0 if ready else 2)
except (ValueError,TypeError,KeyError,OverflowError):
    sys.exit(78)
'
}
incompatible_source() {
  printf '[失败] 已有 Liquidity 缺少/不支持 agg_trade_transport；请手动重启最新行情二进制，不会替换共享进程\n' >&2
  exit 78
}
readiness=0; research_ready || readiness=$?
if ((readiness == 78)); then incompatible_source; fi
if ((readiness != 1)); then
  printf '[复用] 已有 Liquidity 成交流源 · 不要求盘口 execution-grade\n'
else
  mkdir -p "$(dirname "$UPSTREAM_LOG")"
  TRADING_RUNTIME_ROOT="$RUNTIME_ROOT" BINANCE_REST_GATEWAY_URL="$GATEWAY_URL" \
    BINANCE_REST_CALLER_ID="fixed-joint-liquidity" \
    "$LIQUIDITY_BINARY" liquidity-serve \
    --config "$CONFIG_PATH" --bind "$BIND_ADDR" --interval-ms 500 >"$UPSTREAM_LOG" 2>&1 &
  LIQUIDITY_PID=$!; LIQUIDITY_OWNED=1
  printf '[启动] Liquidity + Wall V2 最小事实源 · pid=%s\n' "$LIQUIDITY_PID"
fi
waited=0
while true; do
  readiness=0; research_ready || readiness=$?
  if ((readiness == 0)); then break; fi
  if ((readiness == 78)); then incompatible_source; fi
  if ((LIQUIDITY_OWNED == 1)); then
    process_is_running "$LIQUIDITY_PID" || { tail -n 30 "$UPSTREAM_LOG" >&2 || true; exit 1; }
  fi
  ((waited < STARTUP_TIMEOUT_SEC)) || { printf '[失败] 成交流研究输入预热超时\n' >&2; exit 1; }
  if ((waited == 0 || waited % 10 == 0)); then printf '[预热] 等待成交流连接与新鲜成交 · %ss/%ss\n' "$waited" "$STARTUP_TIMEOUT_SEC"; fi
  sleep 1; waited=$((waited + 1))
done
printf '[就绪] 新版联合 OOS 事实源已就绪\n'

run_collector --artifact "$ARTIFACT" --output-dir "$OUTPUT_DIR" --liquidity-url "http://${BIND_ADDR}/v1/liquidity/snapshot" &
COLLECTOR_PID=$!
status=0; failures=0
while process_is_running "$COLLECTOR_PID"; do
  if ((LIQUIDITY_OWNED == 1)) && ! process_is_running "$LIQUIDITY_PID"; then
    printf '[失败] 本次启动的 Liquidity 已退出\n' >&2; status=1; break
  fi
  if research_ready; then failures=0; else failures=$((failures+1)); fi
  if ((failures >= 6)); then printf '[失败] 上游持续不合格，停止联合 OOS\n' >&2; status=1; break; fi
  interruptible_sleep 5
done
if ((status != 0)); then exit "$status"; fi
wait "$COLLECTOR_PID"
