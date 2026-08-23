#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"
source scripts/lib/terminal_ui.sh

CONFIG_PATH="${CONFIG_PATH:-config.yaml}"
BIND_ADDR="${BIND_ADDR:-127.0.0.1:8787}"
HEALTH_URL="${HEALTH_URL:-http://${BIND_ADDR}/v1/liquidity/health}"
ALL_STRATEGY_LAUNCHER="${ALL_STRATEGY_LAUNCHER:-scripts/start_all_strategy_research.sh}"
DISPLAY_INTERVAL_SEC="${DISPLAY_INTERVAL_SEC:-5}"
DISPLAY_HEARTBEAT_SEC="${DISPLAY_HEARTBEAT_SEC:-60}"
RESEARCH_LOG="${RESEARCH_LOG:-logs/all_strategy_research_runtime.log}"
RUNTIME_ROOT="${TRADING_RUNTIME_ROOT:-/Users/dongqing/trading_system}"
M2_OUTPUT_DIR="${M2_OUTPUT_DIR:-$RUNTIME_ROOT/logs/ten_minute_m2_future_oos_v3}"
M2_LIVE_STATE_PATH="${M2_LIVE_STATE_PATH:-${M2_OUTPUT_DIR}/m2_live_shadow_state_v1.json}"
M2_REPORT_PATH="${M2_REPORT_PATH:-${M2_OUTPUT_DIR}/m2_future_oos_report_v2.json}"
M2_DASHBOARD_RENDERER="${M2_DASHBOARD_RENDERER:-scripts/lib/ten_minute_m2_dashboard.py}"
RESEARCH_PID=""
BACKEND_OWNED="0"
RESTART_BACKEND="0"
LAST_DISPLAY_SIGNATURE=""
LAST_DISPLAY_EPOCH=0
DISPLAY_INITIALIZED=0
SEEN_M2_EVENT_KEYS="|"
LAST_RENDER_ERROR=""

usage() {
  cat <<'USAGE'
Usage:
  scripts/start_ten_minute_pricing_display.sh [options]

Options:
  --config PATH       Config file path. Default: config.yaml
  --bind ADDR         Liquidity service bind address. Default: 127.0.0.1:8787
  --interval-sec N    Display refresh interval. Default: 5
  --restart-backend   Explicitly take over and restart the research backend
  -h, --help          Show this help

The old Alpha, order-book, Polymarket, discovery and frozen-validation
pipelines run in the background. This terminal displays compact 10-minute
selected-model lifecycle events (RESEARCH ONLY / NO TRADE). Detailed background
output is written to logs/all_strategy_research_runtime.log.
USAGE
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --config)
      CONFIG_PATH="${2:?missing value for --config}"
      shift 2
      ;;
    --bind)
      BIND_ADDR="${2:?missing value for --bind}"
      shift 2
      ;;
    --interval-sec)
      DISPLAY_INTERVAL_SEC="${2:?missing value for --interval-sec}"
      shift 2
      ;;
    --restart-backend)
      RESTART_BACKEND="1"
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      usage >&2
      exit 2
      ;;
  esac
done

if [[ ! -f "$M2_DASHBOARD_RENDERER" ]]; then
  echo "Missing M2/M3 dashboard renderer: $M2_DASHBOARD_RENDERER" >&2
  exit 1
fi

is_running() {
  [[ -n "$1" ]] && kill -0 "$1" 2>/dev/null
}

cleanup() {
  local status=$?
  trap - EXIT INT TERM
  if [[ "$BACKEND_OWNED" == "1" ]] && is_running "$RESEARCH_PID"; then
    kill "$RESEARCH_PID" 2>/dev/null || true
  fi
  if [[ "$BACKEND_OWNED" == "1" && -n "$RESEARCH_PID" ]]; then
    wait "$RESEARCH_PID" 2>/dev/null || true
  fi
  exit "$status"
}

backend_is_healthy() {
  curl --silent --show-error --fail --max-time 3 "$HEALTH_URL" >/dev/null 2>&1
}

file_signature() {
  local path
  for path in "$M2_LIVE_STATE_PATH" "$M2_REPORT_PATH"; do
    if [[ -f "$path" ]]; then
      stat -f '%m:%z' "$path" 2>/dev/null || printf '0:0\n'
    else
      printf '0:0\n'
    fi
  done | tr '\n' ':'
}

render_dashboard_status() {
  python3 "$M2_DASHBOARD_RENDERER" \
    --mode status \
    --state "$M2_LIVE_STATE_PATH" \
    --report "$M2_REPORT_PATH"
}

render_dashboard_events() {
  python3 "$M2_DASHBOARD_RENDERER" \
    --mode events \
    --state "$M2_LIVE_STATE_PATH" \
    --report "$M2_REPORT_PATH"
}

event_key_seen() {
  case "$SEEN_M2_EVENT_KEYS" in
    *"|$1|"*) return 0 ;;
    *) return 1 ;;
  esac
}

remember_event_key() {
  SEEN_M2_EVENT_KEYS="${SEEN_M2_EVENT_KEYS}${1}|"
}

emit_render_error_once() {
  local error="$1"
  if [[ "$error" != "$LAST_RENDER_ERROR" ]]; then
    printf '[模型] 看板渲染失败 · RESEARCH ONLY · NO TRADE · %s\n' "$error"
    LAST_RENDER_ERROR="$error"
  fi
}

trap cleanup EXIT INT TERM
mkdir -p "$(dirname "$RESEARCH_LOG")"

ui_session_header "TEN-MINUTE PRICING + M2/M3" "双模型实时研究看板 | RESEARCH ONLY | NO TRADE"
ui_panel "2-MODEL EVENT STREAM" research \
  "Models     M2-Z | M3结算距离" \
  "Events     窗口开始 → 预测开始 → 预测完成 → 结果结算" \
  "Details    $(ui_repo_path "$RESEARCH_LOG")"

if [[ "$RESTART_BACKEND" == "1" ]] || ! backend_is_healthy; then
  VERBOSE=0 CONFIG_PATH="$CONFIG_PATH" BIND_ADDR="$BIND_ADDR" \
    TRADING_RUNTIME_ROOT="$RUNTIME_ROOT" M2_OUTPUT_DIR="$M2_OUTPUT_DIR" \
    bash "$ALL_STRATEGY_LAUNCHER" \
      >"$RESEARCH_LOG" 2>&1 &
  RESEARCH_PID=$!
  BACKEND_OWNED="1"
  ui_status ready "研究后台已启动 | pid=${RESEARCH_PID}"
  ui_status info "本看板拥有后台生命周期 | Ctrl-C 停止看板与后台"
else
  ui_status ready "已连接现有研究后台 | health=${HEALTH_URL}"
  ui_status info "只停止看板，不重启或停止现有后台"
fi

while [[ "$BACKEND_OWNED" == "0" ]] || is_running "$RESEARCH_PID"; do
  now_epoch="$(date +%s)"
  display_signature="$(file_signature)"

  if [[ "$DISPLAY_INITIALIZED" -eq 0 || "$display_signature" != "$LAST_DISPLAY_SIGNATURE" ]]; then
    if event_output="$(render_dashboard_events 2>&1)"; then
      current_prediction_line=""
      while IFS=$'\t' read -r event_key event_line; do
        [[ -n "$event_key" ]] || continue
        if [[ "$DISPLAY_INITIALIZED" -eq 0 ]]; then
          case "$event_key" in
            window:*) current_prediction_line="" ;;
            prediction-start:*|prediction-complete:*) current_prediction_line="$event_line" ;;
          esac
          remember_event_key "$event_key"
        elif ! event_key_seen "$event_key"; then
          printf '%s\n' "$event_line"
          remember_event_key "$event_key"
        fi
      done <<< "$event_output"

      if [[ "$DISPLAY_INITIALIZED" -eq 0 ]]; then
        if status_output="$(render_dashboard_status 2>&1)"; then
          printf '%s\n' "$status_output"
          [[ -z "$current_prediction_line" ]] || printf '%s\n' "$current_prediction_line"
          DISPLAY_INITIALIZED=1
          LAST_DISPLAY_EPOCH="$now_epoch"
        else
          emit_render_error_once "$status_output"
        fi
      fi
      LAST_RENDER_ERROR=""
    else
      emit_render_error_once "$event_output"
    fi
    LAST_DISPLAY_SIGNATURE="$display_signature"
  fi

  if [[ "$DISPLAY_INITIALIZED" -eq 1 ]] \
    && ((now_epoch - LAST_DISPLAY_EPOCH >= DISPLAY_HEARTBEAT_SEC)); then
    if status_output="$(render_dashboard_status 2>&1)"; then
      printf '%s\n' "$status_output"
      LAST_DISPLAY_EPOCH="$now_epoch"
      LAST_RENDER_ERROR=""
    else
      emit_render_error_once "$status_output"
    fi
  fi

  sleep "$DISPLAY_INTERVAL_SEC"
done

if [[ "$BACKEND_OWNED" == "1" ]]; then
  wait "$RESEARCH_PID"
fi
