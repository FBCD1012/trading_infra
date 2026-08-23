#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$ROOT_DIR/scripts/lib/oos_supervisor.sh"
BINARY="${M4_OOS_BINARY:-$ROOT_DIR/target/release/trading_research}"
SOURCE_DIR="${M4_OOS_SOURCE_DIR:-$ROOT_DIR/logs/ten_minute_m2_future_oos_v3}"
MODEL="${M4_OOS_MODEL:-$ROOT_DIR/artifacts/research_runs/ten_minute_m4_recovery_v2_20260817_r2/m4_dual_head_blended_model_v3.json}"
OUTPUT_DIR="${M4_OOS_OUTPUT_DIR:-$ROOT_DIR/logs/ten_minute_m4_future_oos_v1}"
INTERVAL_SEC="${M4_OOS_INTERVAL_SEC:-15}"
HEARTBEAT_SEC="${M4_OOS_HEARTBEAT_SEC:-60}"
RENDERER="${M4_OOS_RENDERER:-$ROOT_DIR/scripts/lib/ten_minute_m4_dashboard.py}"
ONCE="0"
LAST_STATUS_EPOCH="0"

usage() {
  printf '%s\n' \
    "Usage: scripts/start_ten_minute_m4_future_oos.sh [options]" \
    "" \
    "  --binary PATH       Prebuilt release binary" \
    "  --source-dir PATH   M2/M3 live-shadow OOS directory" \
    "  --model PATH        Frozen M4 dual-head blended v3 model" \
    "  --output-dir PATH   Dedicated M4 future-OOS directory" \
    "  --interval-sec N    Poll interval in seconds (default: 15)" \
    "  --renderer PATH     Compact M4 lifecycle renderer" \
    "  --once              Initialize if needed, then update/display once" \
    "  -h, --help          Show this help"
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --binary) BINARY="${2:?missing value for --binary}"; shift 2 ;;
    --source-dir) SOURCE_DIR="${2:?missing value for --source-dir}"; shift 2 ;;
    --model) MODEL="${2:?missing value for --model}"; shift 2 ;;
    --output-dir) OUTPUT_DIR="${2:?missing value for --output-dir}"; shift 2 ;;
    --interval-sec) INTERVAL_SEC="${2:?missing value for --interval-sec}"; shift 2 ;;
    --renderer) RENDERER="${2:?missing value for --renderer}"; shift 2 ;;
    --once) ONCE="1"; shift ;;
    -h|--help) usage; exit 0 ;;
    *) printf 'unknown option: %s\n' "$1" >&2; usage >&2; exit 2 ;;
  esac
done

if [[ ! -x "$BINARY" ]]; then
  printf 'M4 future OOS release binary is missing or not executable: %s\n' "$BINARY" >&2
  exit 78
fi
if [[ ! -f "$SOURCE_DIR/m2_live_shadow_state_v1.json" ]]; then
  printf 'M4 future OOS live source state is missing: %s\n' "$SOURCE_DIR/m2_live_shadow_state_v1.json" >&2
  exit 78
fi
if [[ ! -f "$MODEL" ]]; then
  printf 'M4 future OOS model is missing: %s\n' "$MODEL" >&2
  exit 78
fi
if [[ ! -f "$RENDERER" ]]; then
  printf 'M4 future OOS dashboard renderer is missing: %s\n' "$RENDERER" >&2
  exit 78
fi
if [[ ! "$INTERVAL_SEC" =~ ^[1-9][0-9]*$ ]]; then
  printf 'M4 future OOS interval must be a positive integer: %s\n' "$INTERVAL_SEC" >&2
  exit 2
fi

run_oos_child() {
  local child_status
  mkdir -p "$OUTPUT_DIR"
  set +e
  run_child "$@" >>"$RUNTIME_LOG" 2>&1
  child_status=$?
  set -e
  if [[ "$STOP_REQUESTED" == "1" ]]; then
    return 130
  fi
  if [[ "$child_status" -ne 0 ]]; then
    printf '[M4 OOS] 后台更新失败 · status=%s · 详情=%s\n' \
      "$child_status" "$RUNTIME_LOG" >&2
  fi
  return "$child_status"
}

run_oos_init_child() {
  local child_status init_log
  init_log="$(mktemp "${TMPDIR:-/tmp}/m4-future-oos-init.XXXXXX")"
  set +e
  run_child "$@" >"$init_log" 2>&1
  child_status=$?
  set -e
  if [[ "$STOP_REQUESTED" == "1" ]]; then
    rm -f "$init_log"
    return 130
  fi
  if [[ "$child_status" -ne 0 ]]; then
    cat "$init_log" >&2
    rm -f "$init_log"
    printf '[M4 OOS] 初始化失败 · status=%s\n' "$child_status" >&2
    return "$child_status"
  fi
  mkdir -p "$OUTPUT_DIR"
  cat "$init_log" >>"$RUNTIME_LOG"
  rm -f "$init_log"
}

oos_supervisor_init

SOURCE_STATE="$SOURCE_DIR/m2_live_shadow_state_v1.json"
STATE_PATH="$OUTPUT_DIR/m4_future_oos_state_v1.json"
CURSOR_FILE="$OUTPUT_DIR/m4_future_oos_dashboard_cursor_v1.txt"
RUNTIME_LOG="$OUTPUT_DIR/m4_future_oos_runtime.log"

render_dashboard() {
  local mode="$1"
  python3 "$RENDERER" \
    --mode "$mode" \
    --state "$STATE_PATH" \
    --source-state "$SOURCE_STATE"
}

emit_new_events() {
  local event_output="$1"
  local cursor_tmp event_key event_line fresh_cursor latest_window_key emit_current
  mkdir -p "$OUTPUT_DIR"
  fresh_cursor="0"
  [[ -s "$CURSOR_FILE" ]] || fresh_cursor="1"
  touch "$CURSOR_FILE"
  cursor_tmp="$(mktemp "$OUTPUT_DIR/.m4-dashboard-cursor.XXXXXX")"
  cp "$CURSOR_FILE" "$cursor_tmp"
  latest_window_key=""
  if [[ "$fresh_cursor" == "1" ]]; then
    while IFS=$'\t' read -r event_key event_line; do
      case "$event_key" in
        window:*) latest_window_key="$event_key" ;;
      esac
    done <<<"$event_output"
  fi
  emit_current="1"
  [[ "$fresh_cursor" == "1" && -n "$latest_window_key" ]] && emit_current="0"
  while IFS=$'\t' read -r event_key event_line; do
    [[ -n "$event_key" ]] || continue
    [[ "$event_key" == "$latest_window_key" ]] && emit_current="1"
    if ! grep -Fqx -- "$event_key" "$cursor_tmp"; then
      [[ "$emit_current" == "0" ]] || printf '%s\n' "$event_line"
      printf '%s\n' "$event_key" >>"$cursor_tmp"
    fi
  done <<<"$event_output"
  mv "$cursor_tmp" "$CURSOR_FILE"
}

if [[ ! -f "$OUTPUT_DIR/m4_future_oos_state_v1.json" ]]; then
  run_oos_init_child "$BINARY" ten-minute-m4 oos init \
    --source-dir "$SOURCE_DIR" \
    --model "$MODEL" \
    --output-dir "$OUTPUT_DIR"
fi

while [[ "$STOP_REQUESTED" == "0" ]]; do
  run_oos_child "$BINARY" ten-minute-m4 oos update --output-dir "$OUTPUT_DIR"
  [[ "$STOP_REQUESTED" == "1" ]] && break

  if event_output="$(render_dashboard events)"; then
    emit_new_events "$event_output"
  else
    printf '[M4看板] 生命周期事件渲染失败 · RESEARCH ONLY · NO TRADE\n' >&2
  fi

  now_epoch="$(date +%s)"
  if [[ "$ONCE" == "1" ]] || ((now_epoch - LAST_STATUS_EPOCH >= HEARTBEAT_SEC)); then
    if status_output="$(render_dashboard status)"; then
      printf '%s\n' "$status_output"
      LAST_STATUS_EPOCH="$now_epoch"
    else
      printf '[M4看板] 窗口状态渲染失败 · RESEARCH ONLY · NO TRADE\n' >&2
    fi
  fi

  [[ "$ONCE" == "1" || "$STOP_REQUESTED" == "1" ]] && break

  interruptible_sleep "$INTERVAL_SEC"
done
