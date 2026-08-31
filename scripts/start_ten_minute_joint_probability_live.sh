#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$ROOT_DIR/scripts/lib/process_tree.sh"

RUNTIME_ROOT="${TRADING_RUNTIME_ROOT:-/Users/dongqing/trading_system}"
JOINT_LIVE_LAUNCHER="${JOINT_PROBABILITY_LIVE_UPSTREAM:-$ROOT_DIR/scripts/start_ten_minute_joint_live.sh}"
OOS_LAUNCHER="${JOINT_PROBABILITY_LIVE_OOS:-$ROOT_DIR/scripts/start_ten_minute_joint_probability_oos.sh}"
ARTIFACT="${JOINT_PROBABILITY_ARTIFACT:-$RUNTIME_ROOT/artifacts/research_runs/ten_minute_joint_probability_v1_20260831_r1/joint_probability_artifact_v1.json}"
JOINT_DIR="${JOINT_PROBABILITY_SOURCE_DIR:-$RUNTIME_ROOT/logs/ten_minute_joint_shadow_v1}"
OUTPUT_DIR="${JOINT_PROBABILITY_OOS_DIR:-$RUNTIME_ROOT/logs/ten_minute_joint_probability_future_oos_v1}"
UPSTREAM_LOG="${JOINT_PROBABILITY_UPSTREAM_LOG:-$RUNTIME_ROOT/logs/ten_minute_joint_probability_upstream.log}"
STARTUP_TIMEOUT_SEC="${JOINT_PROBABILITY_STARTUP_TIMEOUT_SEC:-180}"
FRESHNESS_SEC="${JOINT_PROBABILITY_FRESHNESS_SEC:-30}"

UPSTREAM_PID=""
UPSTREAM_OWNED="0"
OOS_PID=""

usage() {
  printf '%s\n' \
    "Usage: scripts/start_ten_minute_joint_probability_live.sh [options]" \
    "" \
    "一键启动完整联合管道，终端只显示联合概率。" \
    "" \
    "  --joint-live-launcher PATH  Full supervised upstream launcher" \
    "  --oos-launcher PATH         Probability-only OOS launcher" \
    "  --artifact PATH             Frozen joint probability artifact" \
    "  --joint-shadow-dir PATH     Joint-shadow source directory" \
    "  --output-dir PATH           Dedicated Future OOS output" \
    "  --upstream-log PATH         Hidden upstream lifecycle log" \
    "  --startup-timeout-sec N     Fresh-state startup timeout" \
    "  --freshness-sec N           Joint-shadow freshness limit" \
    "  -h, --help                  Show this help"
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --joint-live-launcher) JOINT_LIVE_LAUNCHER="${2:?missing value}"; shift 2 ;;
    --oos-launcher) OOS_LAUNCHER="${2:?missing value}"; shift 2 ;;
    --artifact) ARTIFACT="${2:?missing value}"; shift 2 ;;
    --joint-shadow-dir) JOINT_DIR="${2:?missing value}"; shift 2 ;;
    --output-dir) OUTPUT_DIR="${2:?missing value}"; shift 2 ;;
    --upstream-log) UPSTREAM_LOG="${2:?missing value}"; shift 2 ;;
    --startup-timeout-sec) STARTUP_TIMEOUT_SEC="${2:?missing value}"; shift 2 ;;
    --freshness-sec) FRESHNESS_SEC="${2:?missing value}"; shift 2 ;;
    -h|--help) usage; exit 0 ;;
    *) printf 'unknown option: %s\n' "$1" >&2; usage >&2; exit 2 ;;
  esac
done

for value in "$STARTUP_TIMEOUT_SEC" "$FRESHNESS_SEC"; do
  [[ "$value" =~ ^[1-9][0-9]*$ ]] || { printf 'timing limits must be positive integers\n' >&2; exit 2; }
done
[[ -x "$JOINT_LIVE_LAUNCHER" ]] || { printf 'joint live launcher is missing: %s\n' "$JOINT_LIVE_LAUNCHER" >&2; exit 78; }
[[ -x "$OOS_LAUNCHER" ]] || { printf 'joint OOS launcher is missing: %s\n' "$OOS_LAUNCHER" >&2; exit 78; }
[[ -f "$ARTIFACT" ]] || { printf 'joint artifact is missing: %s\n' "$ARTIFACT" >&2; exit 78; }

STATE_FILE="$JOINT_DIR/joint_shadow_state_v1.json"
RUNTIME_LOCK="$JOINT_DIR/joint_shadow_runtime_v1.lock"
mkdir -p "$JOINT_DIR" "$OUTPUT_DIR" "$(dirname "$UPSTREAM_LOG")"

file_age_sec() {
  local modified now
  modified="$(stat -f '%m' "$1" 2>/dev/null || stat -c '%Y' "$1" 2>/dev/null)" || return 1
  now="$(date +%s)"
  printf '%s\n' "$((now - modified))"
}

state_is_fresh() {
  local age
  [[ -f "$STATE_FILE" ]] || return 1
  age="$(file_age_sec "$STATE_FILE")" || return 1
  ((age <= FRESHNESS_SEC))
}

state_age_label() {
  local age
  if [[ ! -f "$STATE_FILE" ]]; then
    printf '%s' '尚未写入'
    return
  fi
  age="$(file_age_sec "$STATE_FILE" 2>/dev/null)" || {
    printf '%s' '无法读取'
    return
  }
  printf '%ss' "$age"
}

joint_owner_is_live() {
  local owner_pid=""
  [[ -r "$RUNTIME_LOCK" ]] || return 1
  owner_pid="$(tr -d '[:space:]' < "$RUNTIME_LOCK")"
  [[ "$owner_pid" =~ ^[0-9]+$ ]] || return 1
  kill -0 "$owner_pid" 2>/dev/null
}

cleanup() {
  local status="${1:-$?}"
  trap - EXIT INT TERM
  if [[ -n "$OOS_PID" ]]; then
    request_process_stop "$OOS_PID" TERM
    stop_process_tree "$OOS_PID" 5
    wait "$OOS_PID" 2>/dev/null || true
  fi
  if [[ "$UPSTREAM_OWNED" == "1" && -n "$UPSTREAM_PID" ]]; then
    request_process_stop "$UPSTREAM_PID" TERM
    stop_process_tree "$UPSTREAM_PID" 20
    wait "$UPSTREAM_PID" 2>/dev/null || true
  fi
  exit "$status"
}
trap 'cleanup $?' EXIT
trap 'cleanup 130' INT
trap 'cleanup 143' TERM

if ! state_is_fresh || ! joint_owner_is_live; then
  TRADING_RUNTIME_ROOT="$RUNTIME_ROOT" bash "$JOINT_LIVE_LAUNCHER" \
    --joint-dir "$JOINT_DIR" >"$UPSTREAM_LOG" 2>&1 &
  UPSTREAM_PID=$!
  UPSTREAM_OWNED="1"
  waited=0
  next_progress_report=0
  sleep 1
  waited=1
  while ! state_is_fresh || ! joint_owner_is_live; do
    if ! process_is_running "$UPSTREAM_PID"; then
      printf '[失败] 联合上游启动失败，查看 %s\n' "$UPSTREAM_LOG" >&2
      exit 1
    fi
    if ((waited >= next_progress_report)); then
      printf '[预热] 联合状态尚未新鲜 · 状态年龄=%s · 已等待=%ss/%ss · 上游日志=%s\n' \
        "$(state_age_label)" "$waited" "$STARTUP_TIMEOUT_SEC" "$UPSTREAM_LOG"
      next_progress_report=$((waited + 5))
    fi
    if ((waited >= STARTUP_TIMEOUT_SEC)); then
      printf '[失败] joint-shadow 在 %ss 内未恢复新鲜，查看 %s\n' "$STARTUP_TIMEOUT_SEC" "$UPSTREAM_LOG" >&2
      exit 1
    fi
    sleep 1
    waited=$((waited + 1))
  done
fi

TRADING_RUNTIME_ROOT="$RUNTIME_ROOT" bash "$OOS_LAUNCHER" \
  --artifact "$ARTIFACT" \
  --joint-shadow-dir "$JOINT_DIR" \
  --output-dir "$OUTPUT_DIR" &
OOS_PID=$!

while process_is_running "$OOS_PID"; do
  if [[ "$UPSTREAM_OWNED" == "1" ]] && ! process_is_running "$UPSTREAM_PID"; then
    printf '[失败] 联合上游已退出，查看 %s\n' "$UPSTREAM_LOG" >&2
    exit 1
  fi
  sleep 1
done

set +e
wait "$OOS_PID"
status=$?
set -e
OOS_PID=""
exit "$status"
