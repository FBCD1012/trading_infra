#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"
source scripts/lib/terminal_ui.sh
source scripts/lib/process_tree.sh
source scripts/lib/research_supervision.sh
source scripts/lib/single_instance.sh
source scripts/lib/binance_rest_gateway.sh

CONFIG_PATH="${CONFIG_PATH:-config.yaml}"
BIND_ADDR="${BIND_ADDR:-127.0.0.1:8787}"
RUNTIME_ROOT="${TRADING_RUNTIME_ROOT:-/Users/dongqing/trading_system}"
M2_DATA_DIR="${M2_DATA_DIR:-$RUNTIME_ROOT/logs}"
M2_OUTPUT_DIR="${M2_OUTPUT_DIR:-$M2_DATA_DIR/ten_minute_m2_future_oos_v3}"
M2_SAMPLES_PATH="${M2_SAMPLES_PATH:-$M2_DATA_DIR/ten_minute_pricing_samples_v4.csv}"
M2_MARKOUTS_PATH="${M2_MARKOUTS_PATH:-$M2_DATA_DIR/ten_minute_pricing_markouts_v4.csv}"
M2_MICROSTRUCTURE_PATH="${M2_MICROSTRUCTURE_PATH:-$M2_DATA_DIR/microstructure_state_samples_v4.csv}"
HEALTH_URL="${HEALTH_URL:-http://${BIND_ADDR}/v1/liquidity/health}"
STARTUP_TIMEOUT_SEC="${STARTUP_TIMEOUT_SEC:-90}"
ALPHA_MIN_SAMPLES="${ALPHA_MIN_SAMPLES:-5}"
MICRO_MIN_SAMPLES="${MICRO_MIN_SAMPLES:-20}"
SESSION_ID="${SESSION_ID:-$(date -u +%Y%m%dT%H%M%SZ)}"
SESSION_DIR="${SESSION_DIR:-artifacts/research_runs/sessions/all_strategy_${SESSION_ID}}"
SUPERVISOR_STATUS_FILE="${SESSION_DIR}/supervisor_status.json"
PORT="${BIND_ADDR##*:}"
ALL_STRATEGY_LOCK_DIR="${ALL_STRATEGY_LOCK_DIR:-artifacts/research_runtime/all_strategy.lock}"
SHARED_BIN_PATH="${TRADING_SYSTEM_BIN_PATH:-target/release/trading_system}"
RESEARCH_BIN_PATH="${TRADING_RESEARCH_BIN_PATH:-target/release/trading_research}"

SUPERVISOR_PID=""
MICRO_WATCH_PID=""
M2_FUTURE_PID=""
M2_FUTURE_DISABLED="0"
M2_SHADOW_PID=""
M2_SHADOW_DISABLED="0"
CLEANUP_STARTED="0"
SUPERVISOR_EXIT_GRACE_SEC="${SUPERVISOR_EXIT_GRACE_SEC:-45}"
EXIT_GRACE_SEC="${EXIT_GRACE_SEC:-50}"
TAKEOVER_GRACE_SEC="${TAKEOVER_GRACE_SEC:-60}"

is_running() {
  local pid="$1"
  [[ -n "$pid" ]] && kill -0 "$pid" 2>/dev/null
}

start_micro_watcher() {
  CONFIG_PATH="$CONFIG_PATH" \
  HEALTH_URL="$HEALTH_URL" \
  WINDOW_HOURS=2 \
  SLOT_HOURS=2 \
  OFFSET_MAX_MINUTES=0 \
  SETTLEMENT_DELAY_SEC=600 \
  MIN_SAMPLES="$MICRO_MIN_SAMPLES" \
  ALPHA_MIN_SAMPLES="$ALPHA_MIN_SAMPLES" \
  ALPHA_SELECTED_ONLY=0 \
  ALPHA_EXECUTION_ALLOWED_ONLY=0 \
  GENERATION_ID="$SESSION_ID" \
  RUN_ONCE=0 \
  POLY_TWO_LEG_REPORT_ENABLED=1 \
  STATE_FILE="${SESSION_DIR}/microstructure_forward.state" \
  REPORT_QUEUE_DIR="${SESSION_DIR}/report_queue" \
    bash scripts/watch_microstructure_edge.sh &
  MICRO_WATCH_PID=$!
}

start_m2_future_oos() {
  M2_OOS_BINARY="$RESEARCH_BIN_PATH" \
  M2_OOS_MARKOUTS="$M2_MARKOUTS_PATH" \
  M2_OOS_MICROSTRUCTURE="$M2_MICROSTRUCTURE_PATH" \
  M2_OOS_OUTPUT_DIR="$M2_OUTPUT_DIR" \
    bash scripts/start_ten_minute_m2_future_oos.sh &
  M2_FUTURE_PID=$!
}

start_m2_shadow() {
  TRADING_RESEARCH_BIN_PATH="$RESEARCH_BIN_PATH" \
  M2_SAMPLES_PATH="$M2_SAMPLES_PATH" \
  M2_OUTPUT_DIR="$M2_OUTPUT_DIR" \
    bash scripts/start_ten_minute_m2_shadow.sh &
  M2_SHADOW_PID=$!
}

cleanup() {
  local status="${1:-$?}"
  if [[ "$CLEANUP_STARTED" == "1" ]]; then
    return
  fi
  CLEANUP_STARTED="1"
  begin_process_cleanup
  arm_force_cleanup_on_second_signal \
    "$SUPERVISOR_PID" "$MICRO_WATCH_PID" "$M2_FUTURE_PID" "$M2_SHADOW_PID"
  # The supervisor receives its stop request first, which disables restart.
  # Watchers receive their requests before any wait so all direct children can
  # drain concurrently.
  request_process_stop "$SUPERVISOR_PID"
  request_process_stop "$MICRO_WATCH_PID"
  request_process_stop "$M2_FUTURE_PID"
  request_process_stop "$M2_SHADOW_PID"
  wait_for_processes_stop "$EXIT_GRACE_SEC" \
    "$SUPERVISOR_PID" "$MICRO_WATCH_PID" "$M2_FUTURE_PID" "$M2_SHADOW_PID" || true
  force_and_reap_process "$SUPERVISOR_PID" "研究监督器"
  force_and_reap_process "$MICRO_WATCH_PID" "盘口研究观察器"
  force_and_reap_process "$M2_FUTURE_PID" "M2/M3未来OOS"
  force_and_reap_process "$M2_SHADOW_PID" "M2/M3实时影子"
  binance_rest_gateway_stop_owned
  release_single_instance_lock "$ALL_STRATEGY_LOCK_DIR"
  exit "$status"
}

trap 'cleanup $?' EXIT
trap 'cleanup 130' INT
trap 'cleanup 143' TERM
mkdir -p "$(dirname "$ALL_STRATEGY_LOCK_DIR")"
lock_status=0
replace_live_single_instance_lock \
  "$ALL_STRATEGY_LOCK_DIR" \
  "scripts/start_all_strategy_research.sh" \
  "$TAKEOVER_GRACE_SEC" || lock_status=$?
if [[ "$lock_status" != "0" ]]; then
  echo "[错误] 无法安全接管完整策略会话 status=${lock_status} lock=${ALL_STRATEGY_LOCK_DIR}" >&2
  exit 1
fi
ui_status ready "完整策略会话锁已取得 | 重复启动自动接管"
mkdir -p "$SESSION_DIR"

if [[ -n "${TRADING_SYSTEM_BIN_PATH:-}" ]]; then
  if [[ ! -x "$SHARED_BIN_PATH" ]]; then
    echo "[错误] 上层指定的 trading_system 二进制不可执行：${SHARED_BIN_PATH}" >&2
    exit 1
  fi
  ui_status info "复用上层已构建 trading_system | ${SHARED_BIN_PATH}"
else
  ui_status wait "在健康监督启动前构建 trading_system --release"
  cargo build --release --quiet --bin trading_system
  ui_status ready "Runtime 构建完成 | binary=${SHARED_BIN_PATH}"
fi

# Research readiness is independent of whether the runtime binary was supplied.
if [[ -n "${TRADING_RESEARCH_BIN_PATH:-}" ]]; then
  if [[ ! -x "$RESEARCH_BIN_PATH" ]]; then
    echo "[错误] 指定的 trading_research 二进制不可执行：${RESEARCH_BIN_PATH}" >&2
    exit 1
  fi
else
  cargo build --release --quiet --bin trading_research --features research-cli
fi
if [[ -z "${BINANCE_REST_GATEWAY_BINARY:-}" ]]; then
  cargo build --release --quiet -p trading-infra --bin binance_rest_gateway
fi
ui_status ready "Runtime/Research/Gateway 构建完成 | runtime=${SHARED_BIN_PATH} | research=${RESEARCH_BIN_PATH}"
export BINANCE_REST_CALLER_ID="${BINANCE_REST_CALLER_ID:-all-strategy-research}"
BINANCE_REST_GATEWAY_BINARY="${BINANCE_REST_GATEWAY_BINARY:-$ROOT_DIR/target/release/binance_rest_gateway}"
binance_rest_gateway_ensure "$CONFIG_PATH"

listener_pid() {
  lsof -tiTCP:"$PORT" -sTCP:LISTEN 2>/dev/null | head -n 1 || true
}

OLD_LISTENER_PID="$(listener_pid)"
NEW_LISTENER_PID=""

ui_session_header "ALL-STRATEGY RESEARCH" "BTCUSDT | all Alpha stages + order-book research"
ui_panel "ALPHA RESEARCH" research \
  "Live/Paper/Research all evaluated | stage isolation preserved" \
  "Settlement  600s | payout +0.8/-1" \
  "Reports     compressed JSON"
ui_panel "DISCOVERY + FROZEN VALIDATION" research \
  "Discovery   continues searching on each completed 2h window" \
  "Frozen      immutable candidates use post-freeze samples only" \
  "Promotion   reports only | Paper/Live unchanged"
ui_panel "POLY 2x5M + BINANCE 10M" research \
  "Poly        C1/C2 exact clocks | M0/M3/M5/M8 as-of" \
  "Models      Markov path + independent Binance fair + Bayesian fusion" \
  "Safety      fixed +0.8/-1 | Research-only | manual promotion"

EXIT_GRACE_SEC="$SUPERVISOR_EXIT_GRACE_SEC" \
  CONFIG_PATH="$CONFIG_PATH" BIND_ADDR="$BIND_ADDR" STATUS_FILE="$SUPERVISOR_STATUS_FILE" \
  TRADING_RUNTIME_ROOT="$RUNTIME_ROOT" \
  TRADING_SYSTEM_BIN_PATH="$SHARED_BIN_PATH" \
  bash scripts/start_research_supervised.sh --config "$CONFIG_PATH" --bind "$BIND_ADDR" &
SUPERVISOR_PID=$!

started_at="$(date +%s)"
while true; do
  if ! is_running "$SUPERVISOR_PID"; then
    echo "[错误] 研究监督器在盘口就绪前退出" >&2
    wait "$SUPERVISOR_PID"
    exit $?
  fi
  NEW_LISTENER_PID="$(listener_pid)"
  if [[ -f "$SUPERVISOR_STATUS_FILE" ]] \
    && grep -q '"state":"running"' "$SUPERVISOR_STATUS_FILE" \
    && [[ -n "$NEW_LISTENER_PID" ]] \
    && [[ -z "$OLD_LISTENER_PID" || "$NEW_LISTENER_PID" != "$OLD_LISTENER_PID" ]] \
    && curl --silent --show-error --fail --max-time 3 "$HEALTH_URL" >/dev/null 2>&1; then
    break
  fi
  if (( $(date +%s) - started_at >= STARTUP_TIMEOUT_SEC )); then
    echo "[错误] 等待盘口健康检查超过 ${STARTUP_TIMEOUT_SEC}s：${HEALTH_URL}" >&2
    exit 1
  fi
  sleep 1
done
ui_status ready "盘口与全策略实时采样已就绪 | health=${HEALTH_URL}"

start_micro_watcher
start_m2_future_oos
start_m2_shadow

ui_status ready "统一窗口分析已启动 | Alpha/盘口/两腿概率=${MICRO_WATCH_PID}"
ui_status ready "M2/M3未来OOS=${M2_FUTURE_PID} | 实时影子=${M2_SHADOW_PID} | 研究不可执行"
ui_status info "按 Ctrl-C 停止本次会话；运行数据和报告继续按配置压缩轮转"

while true; do
  if ! is_running "$SUPERVISOR_PID"; then
    wait "$SUPERVISOR_PID"
    exit $?
  fi
  if ! is_running "$MICRO_WATCH_PID"; then
    watcher_status=0
    wait "$MICRO_WATCH_PID" || watcher_status=$?
    ui_status warn "盘口/融合报告 watcher 异常退出 status=${watcher_status} | Discovery 主服务继续"
    interruptible_sleep 5
    start_micro_watcher
    ui_status ready "盘口/融合报告 watcher 已重启 | pid=${MICRO_WATCH_PID}"
  fi
  if [[ "$M2_FUTURE_DISABLED" == "0" ]] && ! is_running "$M2_FUTURE_PID"; then
    m2_future_status=0
    wait "$M2_FUTURE_PID" || m2_future_status=$?
    if research_child_should_restart "$m2_future_status"; then
      ui_status warn "M2/M3未来OOS异常退出 status=${m2_future_status} | 主服务继续"
      interruptible_sleep 5
      start_m2_future_oos
      ui_status ready "M2/M3未来OOS已重启 | pid=${M2_FUTURE_PID}"
    else
      M2_FUTURE_DISABLED="1"
      M2_FUTURE_PID=""
      ui_status warn "M2/M3未来OOS配置无效 status=${m2_future_status} | 已停止重启，主服务继续"
    fi
  fi
  if [[ "$M2_SHADOW_DISABLED" == "0" ]] && ! is_running "$M2_SHADOW_PID"; then
    m2_shadow_status=0
    wait "$M2_SHADOW_PID" || m2_shadow_status=$?
    if research_child_should_restart "$m2_shadow_status"; then
      ui_status warn "M2/M3实时影子异常退出 status=${m2_shadow_status} | 主服务继续"
      interruptible_sleep 5
      start_m2_shadow
      ui_status ready "M2/M3实时影子已重启 | pid=${M2_SHADOW_PID}"
    else
      M2_SHADOW_DISABLED="1"
      M2_SHADOW_PID=""
      ui_status warn "M2/M3实时影子配置或运行所有权无效 status=${m2_shadow_status} | 已停止重启，主服务继续"
    fi
  fi
  interruptible_sleep 5
done
