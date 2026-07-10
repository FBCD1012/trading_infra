#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."
source scripts/lib/terminal_ui.sh

BIND_ADDR="${BIND_ADDR:-127.0.0.1:8787}"
HEALTH_URL="${HEALTH_URL:-http://${BIND_ADDR}/v1/liquidity/health}"
CONFIG_PATH="${CONFIG_PATH:-config.yaml}"
STARTUP_TIMEOUT_SECS="${STARTUP_TIMEOUT_SECS:-30}"
WINDOW_HOURS="${WINDOW_HOURS:-2}"
SLOT_HOURS="${SLOT_HOURS:-2}"
OFFSET_MAX_MINUTES="${OFFSET_MAX_MINUTES:-0}"
MIN_SAMPLES="${MIN_SAMPLES:-20}"
RUN_ONCE="${RUN_ONCE:-0}"
RELEASE="${RELEASE:-0}"
SESSION_ID="${SESSION_ID:-$(date -u +%Y%m%dT%H%M%SZ)}"
SESSION_DIR="${SESSION_DIR:-artifacts/research_runs/sessions/${SESSION_ID}}"
STATE_FILE="${STATE_FILE:-${SESSION_DIR}/forward.state}"
SERVICES_LOG="${SERVICES_LOG:-${SESSION_DIR}/services.log}"

SERVICES_PID=""
WATCH_PID=""
SERVICES_STARTED="0"

is_running() {
  local pid="$1"
  [[ -n "$pid" ]] && kill -0 "$pid" 2>/dev/null
}

cleanup() {
  local status=$?
  trap - EXIT INT TERM
  if is_running "$WATCH_PID"; then
    kill "$WATCH_PID" 2>/dev/null || true
    wait "$WATCH_PID" 2>/dev/null || true
  fi
  if [[ "$SERVICES_STARTED" == "1" ]] && is_running "$SERVICES_PID"; then
    ui_status info "停止本次研究会话启动的服务 pid=${SERVICES_PID}"
    kill "$SERVICES_PID" 2>/dev/null || true
    wait "$SERVICES_PID" 2>/dev/null || true
  fi
  exit "$status"
}

trap cleanup EXIT INT TERM
mkdir -p "$SESSION_DIR"

# reuse an already healthy service; only clean up processes started here.
ui_logo startup
if curl --silent --show-error --fail --max-time 3 "$HEALTH_URL" >/dev/null 2>&1; then
  ui_status ready "复用已有盘口服务 | health=${HEALTH_URL}"
else
  ui_logo warmup
  ui_status wait "启动盘口与策略服务 | dry_run=1"
  service_args=(--config "$CONFIG_PATH" --bind "$BIND_ADDR")
  if [[ "$RELEASE" == "1" ]]; then
    service_args+=(--release)
  fi
  bash scripts/start_services.sh "${service_args[@]}" >"$SERVICES_LOG" 2>&1 &
  SERVICES_PID=$!
  SERVICES_STARTED="1"

  started_at="$(date +%s)"
  while ! curl --silent --show-error --fail --max-time 3 "$HEALTH_URL" >/dev/null 2>&1; do
    if ! is_running "$SERVICES_PID"; then
      echo "[错误] 研究会话服务启动失败，日志：$SERVICES_LOG" >&2
      exit 1
    fi
    if (( $(date +%s) - started_at >= STARTUP_TIMEOUT_SECS )); then
      echo "[错误] 等待盘口服务超过 ${STARTUP_TIMEOUT_SECS}s，日志：$SERVICES_LOG" >&2
      exit 1
    fi
    sleep 1
  done
  ui_status ready "盘口服务已就绪 | health=${HEALTH_URL}"
fi

ui_logo research
ui_status info "研究窗口=${WINDOW_HOURS}h | 连续=${RUN_ONCE} | min_samples=${MIN_SAMPLES}"
HEALTH_URL="$HEALTH_URL" \
  WINDOW_HOURS="$WINDOW_HOURS" \
  SLOT_HOURS="$SLOT_HOURS" \
  OFFSET_MAX_MINUTES="$OFFSET_MAX_MINUTES" \
  MIN_SAMPLES="$MIN_SAMPLES" \
  RUN_ONCE="$RUN_ONCE" \
  STATE_FILE="$STATE_FILE" \
  bash scripts/watch_microstructure_edge.sh &
WATCH_PID=$!

wait "$WATCH_PID"
