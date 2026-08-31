#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$ROOT_DIR/scripts/lib/oos_supervisor.sh"
source "$ROOT_DIR/scripts/lib/single_instance.sh"
RUNTIME_ROOT="${TRADING_RUNTIME_ROOT:-/Users/dongqing/trading_system}"

BINARY="${PATH_RISK_V2_OOS_BINARY:-$ROOT_DIR/target/release/trading_research}"
CANDIDATE_DIR="${PATH_RISK_V2_OOS_CANDIDATE_DIR:-$RUNTIME_ROOT/artifacts/research_runs/ten_minute_path_risk_v2_coverage_pretrain_20260824_v2}"
FEATURE_TAPE="${PATH_RISK_V2_OOS_FEATURE_TAPE:-$RUNTIME_ROOT/logs/path_risk_v2_feature_tape_v1.csv}"
SETTLEMENT_TAPE="${PATH_RISK_V2_OOS_SETTLEMENT_TAPE:-$RUNTIME_ROOT/logs/path_risk_v2_settlement_tape_v1.csv}"
OUTPUT_DIR="${PATH_RISK_V2_OOS_OUTPUT_DIR:-$RUNTIME_ROOT/logs/ten_minute_path_risk_v2_raw_future_oos_v2}"
INTERVAL_SEC="${PATH_RISK_V2_OOS_INTERVAL_SEC:-15}"
ONCE="0"
RUNTIME_LOCK_ACQUIRED="0"

usage() {
  printf '%s\n' \
    "Usage: scripts/start_ten_minute_path_risk_v2_future_oos.sh [options]" \
    "" \
    "  --binary PATH          Prebuilt trading_research release binary" \
    "  --candidate-dir PATH   Historically eligible frozen V2 candidate" \
    "  --feature-tape PATH    Live causal Path Risk V2 feature tape" \
    "  --settlement-tape PATH Live Path Risk V2 settlement tape" \
    "  --output-dir PATH      Dedicated Future OOS directory" \
    "  --interval-sec N       Poll interval in seconds (default: 15)" \
    "  --once                 Initialize if needed, then update once" \
    "  -h, --help             Show this help"
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --binary) BINARY="${2:?missing value for --binary}"; shift 2 ;;
    --candidate-dir) CANDIDATE_DIR="${2:?missing value for --candidate-dir}"; shift 2 ;;
    --feature-tape) FEATURE_TAPE="${2:?missing value for --feature-tape}"; shift 2 ;;
    --settlement-tape) SETTLEMENT_TAPE="${2:?missing value for --settlement-tape}"; shift 2 ;;
    --output-dir) OUTPUT_DIR="${2:?missing value for --output-dir}"; shift 2 ;;
    --interval-sec) INTERVAL_SEC="${2:?missing value for --interval-sec}"; shift 2 ;;
    --once) ONCE="1"; shift ;;
    -h|--help) usage; exit 0 ;;
    *) printf 'unknown option: %s\n' "$1" >&2; usage >&2; exit 2 ;;
  esac
done

if [[ ! -x "$BINARY" ]]; then
  printf 'Path Risk V2 Future OOS binary is missing or not executable: %s\n' "$BINARY" >&2
  exit 78
fi
if [[ ! -d "$CANDIDATE_DIR" ]]; then
  printf 'Path Risk V2 Future OOS candidate directory is missing: %s\n' "$CANDIDATE_DIR" >&2
  exit 78
fi
if [[ ! -f "$FEATURE_TAPE" || ! -f "$SETTLEMENT_TAPE" ]]; then
  printf 'Path Risk V2 live feature/settlement tape is missing\n' >&2
  exit 78
fi
if [[ ! "$INTERVAL_SEC" =~ ^[1-9][0-9]*$ ]]; then
  printf 'Path Risk V2 Future OOS interval must be a positive integer: %s\n' "$INTERVAL_SEC" >&2
  exit 2
fi

RUNTIME_LOCK_DIR="${PATH_RISK_V2_OOS_RUNTIME_LOCK_DIR:-$OUTPUT_DIR/path_risk_v2_oos_runtime_v2.lock}"
mkdir -p "$(dirname "$RUNTIME_LOCK_DIR")"
lock_status=0
acquire_single_instance_lock \
  "$RUNTIME_LOCK_DIR" \
  "scripts/start_ten_minute_path_risk_v2_future_oos.sh" || lock_status=$?
if [[ "$lock_status" == "2" ]]; then
  printf 'Path Risk V2 OOS launcher already has a live owner: %s\n' "$RUNTIME_LOCK_DIR" >&2
  exit 78
fi
[[ "$lock_status" == "0" ]] || exit 1
RUNTIME_LOCK_ACQUIRED="1"

release_runtime_lock() {
  if [[ "$RUNTIME_LOCK_ACQUIRED" == "1" ]]; then
    release_single_instance_lock "$RUNTIME_LOCK_DIR"
    RUNTIME_LOCK_ACQUIRED="0"
  fi
}
trap release_runtime_lock EXIT

oos_supervisor_init

IDENTITY_PATH="$OUTPUT_DIR/path_risk_v2_future_oos_identity_v2.json"
RUNTIME_LOG="$OUTPUT_DIR/path_risk_v2_future_oos_runtime.log"
STATE_PATH="$OUTPUT_DIR/path_risk_v2_future_oos_state_v2.json"
REPORT_PATH="$OUTPUT_DIR/path_risk_v2_future_oos_report_v2.json"
CURSOR_PATH="$OUTPUT_DIR/path_risk_v2_dashboard_cursor_v2.json"
CONSOLE_LOG="$OUTPUT_DIR/path_risk_v2_console_v2.log"
DASHBOARD_RENDERER="$ROOT_DIR/scripts/lib/ten_minute_path_risk_v2_dashboard.py"

run_and_emit() {
  local child_status child_log
  child_log="$(mktemp "${TMPDIR:-/tmp}/path-risk-v2-oos.XXXXXX")"
  set +e
  run_child "$@" >"$child_log" 2>&1
  child_status=$?
  set -e
  if [[ "$STOP_REQUESTED" == "1" ]]; then
    rm -f "$child_log"
    return 130
  fi
  if [[ "$child_status" -ne 0 ]]; then
    cat "$child_log" >&2
    rm -f "$child_log"
    return "$child_status"
  fi
  mkdir -p "$OUTPUT_DIR"
  tee -a "$RUNTIME_LOG" <"$child_log"
  rm -f "$child_log"
}

run_and_log() {
  local child_status child_log
  child_log="$(mktemp "${TMPDIR:-/tmp}/path-risk-v2-oos.XXXXXX")"
  set +e
  run_child "$@" >"$child_log" 2>&1
  child_status=$?
  set -e
  if [[ "$STOP_REQUESTED" == "1" ]]; then
    rm -f "$child_log"
    return 130
  fi
  mkdir -p "$OUTPUT_DIR"
  cat "$child_log" >>"$RUNTIME_LOG"
  if [[ "$child_status" -ne 0 ]]; then
    cat "$child_log" >&2
  fi
  rm -f "$child_log"
  return "$child_status"
}

render_dashboard() {
  local render_status rendered
  [[ -f "$STATE_PATH" && -f "$REPORT_PATH" ]] || return 0
  set +e
  rendered="$(python3 "$DASHBOARD_RENDERER" \
    --identity "$IDENTITY_PATH" \
    --state "$STATE_PATH" \
    --report "$REPORT_PATH" \
    --feature-tape "$FEATURE_TAPE" \
    --cursor "$CURSOR_PATH" 2>>"$RUNTIME_LOG")"
  render_status=$?
  set -e
  if [[ "$render_status" -ne 0 ]]; then
    printf '[PathRisk V2] 看板渲染失败 · status=%s · 原始OOS继续运行\n' \
      "$render_status" >&2
    return 0
  fi
  if [[ -n "$rendered" ]]; then
    printf '%s\n' "$rendered" | tee -a "$CONSOLE_LOG"
  fi
}

if [[ ! -f "$IDENTITY_PATH" ]]; then
  run_and_emit "$BINARY" ten-minute-path-risk oos-raw-v2 init \
    --candidate-dir "$CANDIDATE_DIR" \
    --feature-tape "$FEATURE_TAPE" \
    --settlement-tape "$SETTLEMENT_TAPE" \
    --output-dir "$OUTPUT_DIR"
fi

while [[ "$STOP_REQUESTED" == "0" ]]; do
  set +e
  run_and_log "$BINARY" ten-minute-path-risk oos-raw-v2 update --output-dir "$OUTPUT_DIR"
  status=$?
  set -e
  if [[ "$status" -ne 0 ]]; then
    [[ "$STOP_REQUESTED" == "1" ]] && break
    printf '[PathRisk V2 OOS] 更新失败 · status=%s · 15秒后重试 · RESEARCH ONLY · NO TRADE\n' "$status" >&2
  else
    render_dashboard
  fi
  [[ "$ONCE" == "1" || "$STOP_REQUESTED" == "1" ]] && break
  interruptible_sleep "$INTERVAL_SEC"
done
