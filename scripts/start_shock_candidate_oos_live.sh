#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$ROOT_DIR/scripts/lib/process_tree.sh"
source "$ROOT_DIR/scripts/lib/binance_rest_gateway.sh"
source "$ROOT_DIR/scripts/lib/shock_oos_supervisor.sh"
source "$ROOT_DIR/scripts/lib/shock_oos_lease.sh"
RUNTIME_ROOT="${TRADING_RUNTIME_ROOT:-/Users/dongqing/trading_system}"
export TRADING_RUNTIME_ROOT="$RUNTIME_ROOT"
export TRADING_SESSION_ID="${TRADING_SESSION_ID:-shock-oos-$(date -u +%Y%m%dT%H%M%SZ)-$$-${RANDOM}}"
export TRADING_OBSERVABILITY_TERMINAL=0
VALIDATE_ONLY=0
case "${1:-}" in
  --validate-only) VALIDATE_ONLY=1; shift ;;
  "") ;;
  *) printf '[失败] 不支持的参数: %s\n' "$1" >&2; exit 2 ;;
esac
[[ $# == 0 ]] || exit 2

ARTIFACT="${SHOCK_OOS_ARTIFACT:-$RUNTIME_ROOT/artifacts/research_runs/shock_response_exhaustion_20260618_0916_03/frozen_exhaustion_candidate_v2.json}"
OUTPUT_DIR="${SHOCK_OOS_OUTPUT_DIR:-$RUNTIME_ROOT/logs/shock_candidate_future_oos_v3}"
FAILED_RETEST_THRESHOLDS="${FAILED_RETEST_THRESHOLDS:-$RUNTIME_ROOT/artifacts/research_runs/failed_retest_thresholds_v1_20260921_01/thresholds.json}"
# The previous V6 generation is immutable. Runtime sample-admission and
# settlement semantics changed, so the new build must never append to it.
FAILED_RETEST_OUTPUT_DIR="${FAILED_RETEST_OUTPUT_DIR:-$RUNTIME_ROOT/logs/shock_candidate_future_oos_v6_5a202321f0ad}"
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
LIQUIDITY_STARTED_AT_SEC=0; SUPERVISOR_STARTED_AT_SEC=0; OOS_STARTED_AT_SEC=0

cleanup() {
  local status=$?
  local cleanup_pids=()
  begin_process_cleanup
  [[ -z "$OOS_PID" ]] || cleanup_pids+=("$OOS_PID")
  [[ -z "$SUPERVISOR_PID" ]] || cleanup_pids+=("$SUPERVISOR_PID")
  if ((LIQUIDITY_OWNED == 1)) && [[ -n "$LIQUIDITY_PID" ]]; then cleanup_pids+=("$LIQUIDITY_PID"); fi
  if ((${#cleanup_pids[@]} > 0)); then
    if [[ "${PROCESS_STOP_FORCE:-1}" != 0 ]]; then
      arm_force_cleanup_on_second_signal "${cleanup_pids[@]}"
    fi
    if ! stop_process_trees_parallel 30 "${cleanup_pids[@]}"; then
      case "$status" in 0|130|143) status=1 ;; esac
    fi
  fi
  binance_rest_gateway_stop_owned
  exit "$status"
}
trap cleanup EXIT
trap 'exit 130' INT TERM HUP

# Read-only collision detection precedes any history replay or service start.
python3 "$ROOT_DIR/scripts/lib/shock_oos_lease.py" check "$OUTPUT_DIR" "$SHOCK_OOS_SUPERVISOR_DIR"

[[ -f "$ARTIFACT" ]] || { printf '[失败] 冻结候选不存在: %s\n' "$ARTIFACT" >&2; exit 78; }
[[ -f "$FAILED_RETEST_THRESHOLDS" ]] || { printf '[失败] FailedRetest冻结阈值不存在: %s\n' "$FAILED_RETEST_THRESHOLDS" >&2; exit 78; }
[[ -f "$CONFIG_PATH" ]] || { printf '[失败] 配置不存在: %s\n' "$CONFIG_PATH" >&2; exit 78; }
[[ -x "$LIQUIDITY_BINARY" ]] || { printf '[失败] Liquidity二进制不存在: %s\n' "$LIQUIDITY_BINARY" >&2; exit 78; }
[[ -x "$OOS_BINARY" ]] || { printf '[失败] OOS二进制不存在: %s\n' "$OOS_BINARY" >&2; exit 78; }
[[ -x "$SHOCK_OOS_SUPERVISOR_BINARY" ]] || { printf '[失败] OOS质量监督器不存在: %s\n' "$SHOCK_OOS_SUPERVISOR_BINARY" >&2; exit 78; }
if ((VALIDATE_ONLY == 0)); then
  shock_oos_acquire_launcher_lease "$OUTPUT_DIR" "$SHOCK_OOS_SUPERVISOR_DIR"
fi
if [[ ! -f "$FAILED_RETEST_HISTORY_REPORT" ]]; then
  ((VALIDATE_ONLY == 0)) || { printf '[失败] 历史报告缺失；只读校验不执行重算\n' >&2; exit 78; }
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
OOS_ARGS+=(--continuous-collection-report "${SHOCK_OOS_CONTINUOUS_REPORT:-$RUNTIME_ROOT/logs/continuous_depth_collection_v3/continuous_depth/report.json}")
if ! "$OOS_BINARY" "${OOS_ARGS[@]}" --validate-only; then
  printf '[失败] OOS配置或身份不兼容；行情进程尚未启动，旧数据保持只读\n' >&2
  exit 78
fi

((VALIDATE_ONLY == 0)) || exit 0

wait_for_binance_rest_gateway() {
  local gateway_status=0 deadline_sec now_sec remaining initial_remaining="" waited="0"
  while true; do
    gateway_status=0
    binance_rest_gateway_ensure "$CONFIG_PATH" "$STARTUP_TIMEOUT_SEC" 8>&- 9>&- || gateway_status=$?
    if [[ "$gateway_status" == "0" ]]; then
      if [[ "$waited" == "1" ]]; then
        [[ ! -t 2 ]] || printf '\r\033[2K' >&2
        printf '[恢复] Binance REST冷却结束，继续启动行情采集\n' >&2
      fi
      return 0
    fi
    [[ "$gateway_status" == "75" ]] || return "$gateway_status"
    [[ "$BINANCE_REST_GATEWAY_COOLDOWN_UNTIL_MS" =~ ^[0-9]+$ ]] || {
      printf '[失败] Binance REST冷却状态缺少有效截止时间\n' >&2
      return 1
    }

    waited="1"
    deadline_sec=$(((BINANCE_REST_GATEWAY_COOLDOWN_UNTIL_MS + 999) / 1000))
    initial_remaining=""
    while true; do
      now_sec="$(date +%s)"
      remaining=$((deadline_sec - now_sec))
      ((remaining > 0)) || break
      if [[ -t 2 ]]; then
        printf '\r\033[2K[等待] Binance REST冷却中 · 剩余%ss · 冷却结束后自动启动' "$remaining" >&2
      elif [[ -z "$initial_remaining" || $((remaining % 60)) == 0 ]]; then
        printf '[等待] Binance REST冷却中 · 剩余%ss · 冷却结束后自动启动\n' "$remaining" >&2
      fi
      [[ -n "$initial_remaining" ]] || initial_remaining="$remaining"
      interruptible_sleep 1
    done
    [[ ! -t 2 ]] || printf '\r\033[2K' >&2
  done
}

BINANCE_REST_GATEWAY_BINARY="$GATEWAY_BINARY"
BINANCE_REST_GATEWAY_BIND="$GATEWAY_BIND"
gateway_status=0
wait_for_binance_rest_gateway || gateway_status=$?
[[ "$gateway_status" == "0" ]] || exit "$gateway_status"
GATEWAY_PID="$BINANCE_REST_GATEWAY_PID"; GATEWAY_OWNED="$BINANCE_REST_GATEWAY_OWNED"
SNAPSHOT_URL="http://${BIND_ADDR}/v1/liquidity/snapshot"

source_endpoint_available() {
  curl --silent --show-error --fail --max-time 3 "$SHOCK_OOS_LIQUIDITY_HEALTH_URL" >/dev/null 2>&1
}

start_owned_liquidity() {
  mkdir -p "$(dirname "$UPSTREAM_LOG")"
  TRADING_RUNTIME_ROOT="$RUNTIME_ROOT" BINANCE_REST_GATEWAY_URL="$BINANCE_REST_GATEWAY_URL" BINANCE_REST_CALLER_ID="shock-oos-liquidity" \
    "$LIQUIDITY_BINARY" liquidity-serve --config "$CONFIG_PATH" --bind "$BIND_ADDR" --interval-ms 500 >"$UPSTREAM_LOG" 2>&1 8>&- 9>&- &
  LIQUIDITY_PID=$!; LIQUIDITY_OWNED=1
  LIQUIDITY_STARTED_AT_SEC=$SECONDS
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
    --watch --interval-ms 1000 >"$SUPERVISOR_LOG" 2>&1 8>&- 9>&- &
  SUPERVISOR_PID=$!
  SUPERVISOR_STARTED_AT_SEC=$SECONDS
  printf '[启动] OOS质量监督器 · pid=%s\n' "$SUPERVISOR_PID"
}

start_oos() {
  "$OOS_BINARY" "${OOS_ARGS[@]}" --liquidity-url "$SNAPSHOT_URL" 8>&- 9>&- &
  OOS_PID=$!
  OOS_STARTED_AT_SEC=$SECONDS
  printf '[启动] 多链CLI已启动 · pid=%s · 门禁关闭时冻结样本准入\n' "$OOS_PID"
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
start_oos
liquidity_restart_attempt=0; supervisor_restart_attempt=0; oos_restart_attempt=0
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
    restart_delay=$((5 << supervisor_restart_attempt))
    ((restart_delay <= 60)) || restart_delay=60
    if ((supervisor_restart_attempt < 4)); then supervisor_restart_attempt=$((supervisor_restart_attempt + 1)); fi
    printf '[恢复] OOS质量监督器退出 · %ss后自动重启 · 查看 %s\n' "$restart_delay" "$SUPERVISOR_LOG" >&2
    interruptible_sleep "$restart_delay"
    start_health_supervisor
    continue
  fi
  if [[ -z "$OOS_PID" ]] || ! process_is_running "$OOS_PID"; then
    if ! "$OOS_BINARY" "${OOS_ARGS[@]}" --validate-only >/dev/null; then
      printf '[失败] 多链CLI存在永久配置或身份错误，不再自动重启；旧数据保持只读\n' >&2
      exit 78
    fi
    restart_delay=$((5 << oos_restart_attempt))
    ((restart_delay <= 60)) || restart_delay=60
    if ((oos_restart_attempt < 4)); then oos_restart_attempt=$((oos_restart_attempt + 1)); fi
    printf '[恢复] 多链CLI退出 · %ss后自动重启；样本准入保持fail-closed\n' "$restart_delay" >&2
    interruptible_sleep "$restart_delay"
    start_oos
    continue
  fi
  if ((LIQUIDITY_OWNED == 1 && SECONDS - LIQUIDITY_STARTED_AT_SEC >= 30)); then liquidity_restart_attempt=0; fi
  if ((SECONDS - SUPERVISOR_STARTED_AT_SEC >= 30)); then supervisor_restart_attempt=0; fi
  if ((SECONDS - OOS_STARTED_AT_SEC >= 30)); then oos_restart_attempt=0; fi
  interruptible_sleep 1
done
