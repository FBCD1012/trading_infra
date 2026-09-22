#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$ROOT_DIR/scripts/lib/process_tree.sh"
source "$ROOT_DIR/scripts/lib/binance_rest_gateway.sh"
RUNTIME_ROOT="${TRADING_RUNTIME_ROOT:-/Users/dongqing/trading_system}"
export TRADING_RUNTIME_ROOT="$RUNTIME_ROOT"
export TRADING_SESSION_ID="${TRADING_SESSION_ID:-shock-oos-$(date -u +%Y%m%dT%H%M%SZ)-$$-${RANDOM}}"
export TRADING_OBSERVABILITY_TERMINAL=0

ARTIFACT="${SHOCK_OOS_ARTIFACT:-$RUNTIME_ROOT/artifacts/research_runs/shock_response_exhaustion_20260618_0916_03/frozen_exhaustion_candidate_v2.json}"
OUTPUT_DIR="${SHOCK_OOS_OUTPUT_DIR:-$RUNTIME_ROOT/logs/shock_candidate_future_oos_v3}"
FAILED_RETEST_THRESHOLDS="${FAILED_RETEST_THRESHOLDS:-$RUNTIME_ROOT/artifacts/research_runs/failed_retest_thresholds_v1_20260921_01/thresholds.json}"
FAILED_RETEST_OUTPUT_DIR="${FAILED_RETEST_OUTPUT_DIR:-$RUNTIME_ROOT/logs/shock_candidate_future_oos_v6}"
FAILED_RETEST_HISTORY_OUTPUT_DIR="${FAILED_RETEST_HISTORY_OUTPUT_DIR:-$RUNTIME_ROOT/logs/shock_candidate_future_oos_v6_history}"
FAILED_RETEST_HISTORY_REPORT="${FAILED_RETEST_HISTORY_REPORT:-$FAILED_RETEST_HISTORY_OUTPUT_DIR/report.json}"
FAILED_RETEST_HISTORY_SOURCE_V5_DIR="${FAILED_RETEST_HISTORY_SOURCE_V5_DIR:-$RUNTIME_ROOT/logs/shock_candidate_future_oos_v5}"
AGG_TRADE_EVIDENCE_CSV="${AGG_TRADE_EVIDENCE_CSV:-$RUNTIME_ROOT/logs/agg_trade_evidence_v1.csv}"
CONFIG_PATH="${CONFIG_PATH:-$ROOT_DIR/config.yaml}"
BIND_ADDR="${BIND_ADDR:-127.0.0.1:8787}"
GATEWAY_BIND="${BINANCE_REST_GATEWAY_BIND:-127.0.0.1:18787}"
GATEWAY_BINARY="${BINANCE_REST_GATEWAY_BINARY:-$RUNTIME_ROOT/target/release/binance_rest_gateway}"
LIQUIDITY_BINARY="${SHOCK_OOS_LIQUIDITY_BINARY:-$RUNTIME_ROOT/target/release/trading_system}"
OOS_BINARY="${SHOCK_OOS_BINARY:-$RUNTIME_ROOT/target/release/shock_candidate_oos}"
HISTORY_REPLAY_BINARY="${FAILED_RETEST_HISTORY_REPLAY_BINARY:-$RUNTIME_ROOT/target/release/replay_failed_retest_v6}"
UPSTREAM_LOG="${SHOCK_OOS_UPSTREAM_LOG:-$RUNTIME_ROOT/logs/shock_candidate_upstream.log}"
STARTUP_TIMEOUT_SEC="${SHOCK_OOS_STARTUP_TIMEOUT_SEC:-180}"
GATEWAY_PID=""; GATEWAY_OWNED=0; LIQUIDITY_PID=""; LIQUIDITY_OWNED=0; OOS_PID=""

cleanup() {
  local status=$?
  begin_process_cleanup
  arm_force_cleanup_on_second_signal "$OOS_PID" "${LIQUIDITY_PID:-}" "${GATEWAY_PID:-}"
  [[ -z "$OOS_PID" ]] || stop_process_tree "$OOS_PID" 5
  if ((LIQUIDITY_OWNED == 1)) && [[ -n "$LIQUIDITY_PID" ]]; then stop_process_tree "$LIQUIDITY_PID" 45; fi
  binance_rest_gateway_stop_owned
  exit "$status"
}
trap cleanup EXIT
trap 'exit 130' INT TERM HUP

[[ -f "$ARTIFACT" ]] || { printf '[失败] 冻结候选不存在: %s\n' "$ARTIFACT" >&2; exit 78; }
[[ -f "$FAILED_RETEST_THRESHOLDS" ]] || { printf '[失败] FailedRetest冻结阈值不存在: %s\n' "$FAILED_RETEST_THRESHOLDS" >&2; exit 78; }
[[ -f "$CONFIG_PATH" ]] || { printf '[失败] 配置不存在: %s\n' "$CONFIG_PATH" >&2; exit 78; }
[[ -x "$LIQUIDITY_BINARY" ]] || { printf '[失败] Liquidity二进制不存在: %s\n' "$LIQUIDITY_BINARY" >&2; exit 78; }
[[ -x "$OOS_BINARY" ]] || { printf '[失败] OOS二进制不存在: %s\n' "$OOS_BINARY" >&2; exit 78; }
if [[ ! -f "$FAILED_RETEST_HISTORY_REPORT" ]]; then
  [[ ! -e "$FAILED_RETEST_HISTORY_OUTPUT_DIR" ]] || { printf '[失败] V6历史重算目录不完整: %s\n' "$FAILED_RETEST_HISTORY_OUTPUT_DIR" >&2; exit 78; }
  [[ -x "$HISTORY_REPLAY_BINARY" ]] || { printf '[失败] V6历史重算二进制不存在: %s\n' "$HISTORY_REPLAY_BINARY" >&2; exit 78; }
  [[ -f "$FAILED_RETEST_HISTORY_SOURCE_V5_DIR/episodes.jsonl" ]] || { printf '[失败] V5事件源不存在: %s\n' "$FAILED_RETEST_HISTORY_SOURCE_V5_DIR" >&2; exit 78; }
  [[ -f "$AGG_TRADE_EVIDENCE_CSV" ]] || { printf '[失败] 精确逐笔事实不存在: %s\n' "$AGG_TRADE_EVIDENCE_CSV" >&2; exit 78; }
  printf '[重算] 使用最新精确逐笔事实构建V6历史样本；历史证据与Future OOS分栏\n'
  "$HISTORY_REPLAY_BINARY" \
    --trades-csv "$AGG_TRADE_EVIDENCE_CSV" \
    --source-v5-dir "$FAILED_RETEST_HISTORY_SOURCE_V5_DIR" \
    --thresholds "$FAILED_RETEST_THRESHOLDS" \
    --artifact "$ARTIFACT" \
    --output-dir "$FAILED_RETEST_HISTORY_OUTPUT_DIR"
fi
OOS_ARGS=(
  --artifact "$ARTIFACT"
  --output-dir "$OUTPUT_DIR"
  --failed-retest-thresholds "$FAILED_RETEST_THRESHOLDS"
  --failed-retest-output-dir "$FAILED_RETEST_OUTPUT_DIR"
  --failed-retest-history-report "$FAILED_RETEST_HISTORY_REPORT"
)
"$OOS_BINARY" "${OOS_ARGS[@]}" --validate-only

BINANCE_REST_GATEWAY_BINARY="$GATEWAY_BINARY"
BINANCE_REST_GATEWAY_BIND="$GATEWAY_BIND"
binance_rest_gateway_ensure "$CONFIG_PATH" "$STARTUP_TIMEOUT_SEC"
GATEWAY_PID="$BINANCE_REST_GATEWAY_PID"; GATEWAY_OWNED="$BINANCE_REST_GATEWAY_OWNED"
SNAPSHOT_URL="http://${BIND_ADDR}/v1/liquidity/snapshot"

source_ready() {
  curl --silent --show-error --max-time 3 "$SNAPSHOT_URL" 2>/dev/null | python3 -c '
import json,sys,time,datetime
try:
 b=json.load(sys.stdin); t=b["agg_trade_transport"]; rows=b["snapshot"]["recent_agg_trades"]
 now=int(time.time()*1000); generated=int(datetime.datetime.fromisoformat(b["generated_at"].replace("Z","+00:00")).timestamp()*1000)
 ok=b["schema_version"]=="v1" and b["symbol"]=="BTCUSDT" and t["schema_version"]=="agg_trade_transport.v1" and t["connected"] and t["outage_started_ms"] is None and rows and 0<=now-generated<=2000
 sys.exit(0 if ok else 2)
except Exception: sys.exit(1)
'
}

if source_ready; then
  printf '[复用] 已有实时aggTrade事实源\n'
else
  mkdir -p "$(dirname "$UPSTREAM_LOG")"
  TRADING_RUNTIME_ROOT="$RUNTIME_ROOT" BINANCE_REST_GATEWAY_URL="$BINANCE_REST_GATEWAY_URL" BINANCE_REST_CALLER_ID="shock-oos-liquidity" \
    "$LIQUIDITY_BINARY" liquidity-serve --config "$CONFIG_PATH" --bind "$BIND_ADDR" --interval-ms 500 >"$UPSTREAM_LOG" 2>&1 &
  LIQUIDITY_PID=$!; LIQUIDITY_OWNED=1
  printf '[启动] 实时aggTrade事实源 · pid=%s\n' "$LIQUIDITY_PID"
fi

waited=0
until source_ready; do
  if ((LIQUIDITY_OWNED == 1)); then process_is_running "$LIQUIDITY_PID" || { tail -n 30 "$UPSTREAM_LOG" >&2 || true; exit 1; }; fi
  ((waited < STARTUP_TIMEOUT_SEC)) || { printf '[失败] 成交流预热超时\n' >&2; exit 1; }
  if ((waited == 0 || waited % 10 == 0)); then printf '[预热] 等待实时成交 · %ss/%ss\n' "$waited" "$STARTUP_TIMEOUT_SEC"; fi
  sleep 1; waited=$((waited + 1))
done

"$OOS_BINARY" "${OOS_ARGS[@]}" --liquidity-url "$SNAPSHOT_URL" &
OOS_PID=$!
status=0; failures=0
while process_is_running "$OOS_PID"; do
  if source_ready; then failures=0; else failures=$((failures+1)); fi
  if ((failures >= 6)); then printf '[失败] 实时成交源持续不可用，停止OOS\n' >&2; status=1; break; fi
  interruptible_sleep 5
done
((status == 0)) || exit "$status"
wait "$OOS_PID"
