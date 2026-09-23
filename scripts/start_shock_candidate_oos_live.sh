#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$ROOT_DIR/scripts/lib/process_tree.sh"
source "$ROOT_DIR/scripts/lib/binance_rest_gateway.sh"
source "$ROOT_DIR/scripts/lib/shock_oos_supervisor.sh"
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
SHOCK_OOS_SUPERVISOR_BINARY="${SHOCK_OOS_SUPERVISOR_BINARY:-$RUNTIME_ROOT/target/release/shock_oos_health_probe}"
UPSTREAM_LOG="${SHOCK_OOS_UPSTREAM_LOG:-$RUNTIME_ROOT/logs/shock_candidate_upstream.log}"
SUPERVISOR_LOG="${SHOCK_OOS_SUPERVISOR_LOG:-$RUNTIME_ROOT/logs/shock_candidate_supervisor.log}"
STARTUP_TIMEOUT_SEC="${SHOCK_OOS_STARTUP_TIMEOUT_SEC:-180}"
SHOCK_OOS_DEGRADED_GRACE_MS="${SHOCK_OOS_DEGRADED_GRACE_MS:-10000}"
SHOCK_OOS_RECOVERY_STABLE_MS="${SHOCK_OOS_RECOVERY_STABLE_MS:-30000}"
SHOCK_OOS_SUPERVISOR_DIR="${SHOCK_OOS_SUPERVISOR_DIR:-$RUNTIME_ROOT/logs/shock_candidate_supervisor_v1}"
SHOCK_OOS_SUPERVISOR_STATE="$SHOCK_OOS_SUPERVISOR_DIR/state.json"
SHOCK_OOS_SUPERVISOR_STATUS="$SHOCK_OOS_SUPERVISOR_DIR/status.json"
SHOCK_OOS_LIQUIDITY_HEALTH_URL="http://${BIND_ADDR}/v1/liquidity/health"
SHOCK_OOS_WALL_HEALTH_URL="http://${BIND_ADDR}/v2/liquidity/health"
SHOCK_OOS_GATEWAY_STATUS_URL="http://${GATEWAY_BIND}/v1/status"
GATEWAY_PID=""; GATEWAY_OWNED=0; LIQUIDITY_PID=""; LIQUIDITY_OWNED=0; SUPERVISOR_PID=""; OOS_PID=""

cleanup() {
  local status=$?
  begin_process_cleanup
  arm_force_cleanup_on_second_signal "$OOS_PID" "$SUPERVISOR_PID" "${LIQUIDITY_PID:-}" "${GATEWAY_PID:-}"
  [[ -z "$OOS_PID" ]] || stop_process_tree "$OOS_PID" 5
  [[ -z "$SUPERVISOR_PID" ]] || stop_process_tree "$SUPERVISOR_PID" 5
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
[[ -x "$SHOCK_OOS_SUPERVISOR_BINARY" ]] || { printf '[失败] OOS质量监督器不存在: %s\n' "$SHOCK_OOS_SUPERVISOR_BINARY" >&2; exit 78; }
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
  --supervisor-status-path "$SHOCK_OOS_SUPERVISOR_STATUS"
)
"$OOS_BINARY" "${OOS_ARGS[@]}" --validate-only

BINANCE_REST_GATEWAY_BINARY="$GATEWAY_BINARY"
BINANCE_REST_GATEWAY_BIND="$GATEWAY_BIND"
binance_rest_gateway_ensure "$CONFIG_PATH" "$STARTUP_TIMEOUT_SEC"
GATEWAY_PID="$BINANCE_REST_GATEWAY_PID"; GATEWAY_OWNED="$BINANCE_REST_GATEWAY_OWNED"
SNAPSHOT_URL="http://${BIND_ADDR}/v1/liquidity/snapshot"

source_endpoint_available() {
  curl --silent --show-error --fail --max-time 3 "$SHOCK_OOS_LIQUIDITY_HEALTH_URL" >/dev/null 2>&1
}

start_owned_liquidity() {
  mkdir -p "$(dirname "$UPSTREAM_LOG")"
  TRADING_RUNTIME_ROOT="$RUNTIME_ROOT" BINANCE_REST_GATEWAY_URL="$BINANCE_REST_GATEWAY_URL" BINANCE_REST_CALLER_ID="shock-oos-liquidity" \
    "$LIQUIDITY_BINARY" liquidity-serve --config "$CONFIG_PATH" --bind "$BIND_ADDR" --interval-ms 500 >"$UPSTREAM_LOG" 2>&1 &
  LIQUIDITY_PID=$!; LIQUIDITY_OWNED=1
  printf '[启动] 五流行情与Raw Tape事实源 · pid=%s\n' "$LIQUIDITY_PID"
}

start_health_supervisor() {
  mkdir -p "$SHOCK_OOS_SUPERVISOR_DIR" "$(dirname "$SUPERVISOR_LOG")"
  "$SHOCK_OOS_SUPERVISOR_BINARY" \
    --session-id "$TRADING_SESSION_ID" \
    --liquidity-health-url "$SHOCK_OOS_LIQUIDITY_HEALTH_URL" \
    --wall-health-url "$SHOCK_OOS_WALL_HEALTH_URL" \
    --gateway-status-url "$SHOCK_OOS_GATEWAY_STATUS_URL" \
    --state-path "$SHOCK_OOS_SUPERVISOR_STATE" \
    --output-path "$SHOCK_OOS_SUPERVISOR_STATUS" \
    --degraded-grace-ms "$SHOCK_OOS_DEGRADED_GRACE_MS" \
    --recovery-stable-ms "$SHOCK_OOS_RECOVERY_STABLE_MS" \
    --watch --interval-ms 1000 >"$SUPERVISOR_LOG" 2>&1 &
  SUPERVISOR_PID=$!
  printf '[启动] OOS质量监督器 · pid=%s\n' "$SUPERVISOR_PID"
}

if source_endpoint_available; then
  printf '[复用] 已有行情与Raw Tape事实源\n'
else
  start_owned_liquidity
fi

waited=0
until source_endpoint_available; do
  if ((LIQUIDITY_OWNED == 1)); then process_is_running "$LIQUIDITY_PID" || { tail -n 30 "$UPSTREAM_LOG" >&2 || true; exit 1; }; fi
  ((waited < STARTUP_TIMEOUT_SEC)) || { printf '[失败] 行情健康接口启动超时\n' >&2; exit 1; }
  if ((waited == 0 || waited % 10 == 0)); then printf '[预热] 等待行情健康接口 · %ss/%ss\n' "$waited" "$STARTUP_TIMEOUT_SEC"; fi
  sleep 1; waited=$((waited + 1))
done

start_health_supervisor
last_phase=""; last_blockers=""; gate_line_open=0; probe_failures=0; liquidity_restart_attempt=0; supervisor_restart_attempt=0
while true; do
  if ((LIQUIDITY_OWNED == 1)) && ! process_is_running "$LIQUIDITY_PID"; then
    restart_delay=$((5 << liquidity_restart_attempt))
    ((restart_delay <= 60)) || restart_delay=60
    if ((liquidity_restart_attempt < 4)); then
      liquidity_restart_attempt=$((liquidity_restart_attempt + 1))
    fi
    printf '[恢复] 行情与Raw Tape进程退出 · %ss后自动重启 · 查看 %s\n' "$restart_delay" "$UPSTREAM_LOG" >&2
    interruptible_sleep "$restart_delay"
    start_owned_liquidity
    continue
  fi
  if ! process_is_running "$SUPERVISOR_PID"; then
    if [[ -n "$OOS_PID" ]] && process_is_running "$OOS_PID"; then
      printf '[暂停] 质量监督器退出；联合OOS停止派生样本，Raw Tape继续\n' >&2
      stop_process_tree "$OOS_PID" 15
      OOS_PID=""
    fi
    restart_delay=$((5 << supervisor_restart_attempt))
    ((restart_delay <= 60)) || restart_delay=60
    if ((supervisor_restart_attempt < 4)); then supervisor_restart_attempt=$((supervisor_restart_attempt + 1)); fi
    printf '[恢复] OOS质量监督器退出 · %ss后自动重启 · 查看 %s\n' "$restart_delay" "$SUPERVISOR_LOG" >&2
    interruptible_sleep "$restart_delay"
    start_health_supervisor
    continue
  fi
  state_json="$(shock_oos_read_state 2>/dev/null || true)"
  if [[ -z "$state_json" ]]; then
    probe_failures=$((probe_failures + 1))
    phase="PROBE_GRACE"; blockers="HEALTH_PROBE_FAILED"
    if ((probe_failures <= 4)) && [[ -n "$OOS_PID" ]] && process_is_running "$OOS_PID"; then
      should_run=1
    else
      should_run=0
      phase="PAUSED"
    fi
  else
    probe_failures=0
    supervisor_restart_attempt=0
    phase="$(printf '%s' "$state_json" | shock_oos_state_field phase)"
    if [[ "$phase" == "COLLECTING" ]]; then liquidity_restart_attempt=0; fi
    should_run="$(printf '%s' "$state_json" | shock_oos_state_bool oos_should_run)"
    blockers="$(printf '%s' "$state_json" | shock_oos_state_blockers)"
  fi

  if [[ "$phase" != "$last_phase" || "$blockers" != "$last_blockers" ]]; then
    if ((gate_line_open == 1)); then printf '\r\033[2K\n'; gate_line_open=0; fi
    printf '[门禁] %-24s | %s\n' "$phase" "${blockers:-FULL_GRADE}"
    last_phase="$phase"; last_blockers="$blockers"
  fi

  if [[ "$should_run" == "1" ]]; then
    if ((gate_line_open == 1)); then printf '\r\033[2K'; gate_line_open=0; fi
    if [[ -z "$OOS_PID" ]] || ! process_is_running "$OOS_PID"; then
      "$OOS_BINARY" "${OOS_ARGS[@]}" --liquidity-url "$SNAPSHOT_URL" &
      OOS_PID=$!
      printf '[采集] 联合OOS已恢复 · pid=%s · 仅接收恢复后的完整事件\n' "$OOS_PID"
    fi
  elif [[ -n "$OOS_PID" ]] && process_is_running "$OOS_PID"; then
    printf '[暂停] 联合OOS停止派生样本；五流Raw Tape继续采集\n'
    stop_process_tree "$OOS_PID" 15
    OOS_PID=""
  fi
  if [[ "$should_run" != "1" && -t 1 && -n "$state_json" ]]; then
    gate_line="$(printf '%s' "$state_json" | shock_oos_gate_line)"
    printf '\r\033[2K%s' "$gate_line"
    gate_line_open=1
  fi
  interruptible_sleep 1
done
