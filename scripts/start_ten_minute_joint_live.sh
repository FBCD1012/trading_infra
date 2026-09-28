#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$ROOT_DIR/scripts/lib/process_tree.sh"
source "$ROOT_DIR/scripts/lib/single_instance.sh"
source "$ROOT_DIR/scripts/lib/bounded_log.sh"

RUNTIME_ROOT="${TRADING_RUNTIME_ROOT:-/Users/dongqing/trading_system}"
CONFIG="${JOINT_LIVE_CONFIG:-$ROOT_DIR/config.yaml}"
BIND="${JOINT_LIVE_BIND:-127.0.0.1:8787}"
RUNTIME_BINARY="${JOINT_LIVE_RUNTIME_BINARY:-$ROOT_DIR/target/release/trading_system}"
RESEARCH_BINARY="${JOINT_LIVE_RESEARCH_BINARY:-$ROOT_DIR/target/release/trading_research}"
JOINT_BINARY="${JOINT_LIVE_JOINT_BINARY:-$ROOT_DIR/target/release/ten_minute_joint_shadow}"
SAMPLES="${JOINT_LIVE_SAMPLES:-$RUNTIME_ROOT/logs/ten_minute_pricing_samples_v4.csv}"
PRICING_DATABASE="${JOINT_LIVE_PRICING_DATABASE:-$RUNTIME_ROOT/logs/ten_minute_pricing_source_settlement.sqlite3}"
M2_DIR="${JOINT_LIVE_M2_DIR:-$RUNTIME_ROOT/logs/ten_minute_m2_future_oos_v3}"
PATH_CANDIDATE_DIR="${JOINT_LIVE_PATH_CANDIDATE_DIR:-$RUNTIME_ROOT/artifacts/research_runs/ten_minute_path_risk_v2_coverage_pretrain_20260824_v2}"
PATH_FEATURE_TAPE="${JOINT_LIVE_PATH_FEATURE_TAPE:-$RUNTIME_ROOT/logs/path_risk_v2_feature_tape_v1.csv}"
PATH_SETTLEMENT_TAPE="${JOINT_LIVE_PATH_SETTLEMENT_TAPE:-$RUNTIME_ROOT/logs/path_risk_v2_settlement_tape_v1.csv}"
PATH_DIR="${JOINT_LIVE_PATH_DIR:-$RUNTIME_ROOT/logs/ten_minute_path_risk_v2_raw_future_oos_v2}"
JOINT_DIR="${JOINT_LIVE_JOINT_DIR:-$RUNTIME_ROOT/logs/ten_minute_joint_shadow_v1}"
STARTUP_TIMEOUT_SEC="${JOINT_LIVE_STARTUP_TIMEOUT_SEC:-180}"
FRESHNESS_SEC="${JOINT_LIVE_FRESHNESS_SEC:-60}"
HEALTH_FAILURE_LIMIT="${JOINT_LIVE_HEALTH_FAILURE_LIMIT:-3}"
MAX_RESTARTS="${JOINT_LIVE_MAX_RESTARTS:-2}"
LIQUIDITY_TEXT_LOG_MAX_BYTES="${LIQUIDITY_TEXT_LOG_MAX_BYTES:-134217728}"
LIQUIDITY_TEXT_LOG_RETENTION="${LIQUIDITY_TEXT_LOG_RETENTION:-4}"
VALIDATE_ONLY="0"

LIQUIDITY_PID=""; LIQUIDITY_OWNED="0"
PRICING_PID=""; PRICING_OWNED="0"
M2_PID=""; M2_OWNED="0"
PATH_PID=""; PATH_OWNED="0"
JOINT_PID=""
RESTARTS="0"

usage() {
  printf '%s\n' \
    "Usage: scripts/start_ten_minute_joint_live.sh [options]" \
    "" \
    "  --config PATH              Runtime configuration" \
    "  --bind ADDR                Existing/minimal Liquidity bind" \
    "  --runtime-binary PATH      Prebuilt trading_system binary" \
    "  --research-binary PATH     Prebuilt trading_research binary" \
    "  --joint-binary PATH        Prebuilt joint-shadow binary" \
    "  --samples PATH             Canonical pricing V4 stream" \
    "  --pricing-database PATH    Isolated pricing-source settlement DB" \
    "  --m2-dir PATH              Initialized M2/M3 OOS directory" \
    "  --path-candidate-dir PATH  Frozen Path Risk V2 candidate" \
    "  --path-feature-tape PATH   Live Path Risk feature tape" \
    "  --path-settlement-tape PATH Live Path Risk settlement tape" \
    "  --path-risk-dir PATH       Raw Path Risk V2 OOS directory" \
    "  --joint-dir PATH           Joint audit output directory" \
    "  --startup-timeout-sec N    Upstream readiness timeout" \
    "  --freshness-sec N          State freshness limit" \
    "  --health-failure-limit N   Consecutive health failures" \
    "  --max-restarts N           Bounded owned-child restarts" \
    "  --validate-only            Validate paths without starting" \
    "  -h, --help                 Show this help"
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --config) CONFIG="${2:?missing value}"; shift 2 ;;
    --bind) BIND="${2:?missing value}"; shift 2 ;;
    --runtime-binary) RUNTIME_BINARY="${2:?missing value}"; shift 2 ;;
    --research-binary) RESEARCH_BINARY="${2:?missing value}"; shift 2 ;;
    --joint-binary) JOINT_BINARY="${2:?missing value}"; shift 2 ;;
    --samples) SAMPLES="${2:?missing value}"; shift 2 ;;
    --pricing-database) PRICING_DATABASE="${2:?missing value}"; shift 2 ;;
    --m2-dir) M2_DIR="${2:?missing value}"; shift 2 ;;
    --path-candidate-dir) PATH_CANDIDATE_DIR="${2:?missing value}"; shift 2 ;;
    --path-feature-tape) PATH_FEATURE_TAPE="${2:?missing value}"; shift 2 ;;
    --path-settlement-tape) PATH_SETTLEMENT_TAPE="${2:?missing value}"; shift 2 ;;
    --path-risk-dir) PATH_DIR="${2:?missing value}"; shift 2 ;;
    --joint-dir) JOINT_DIR="${2:?missing value}"; shift 2 ;;
    --startup-timeout-sec) STARTUP_TIMEOUT_SEC="${2:?missing value}"; shift 2 ;;
    --freshness-sec) FRESHNESS_SEC="${2:?missing value}"; shift 2 ;;
    --health-failure-limit) HEALTH_FAILURE_LIMIT="${2:?missing value}"; shift 2 ;;
    --max-restarts) MAX_RESTARTS="${2:?missing value}"; shift 2 ;;
    --validate-only) VALIDATE_ONLY="1"; shift ;;
    -h|--help) usage; exit 0 ;;
    *) printf 'unknown option: %s\n' "$1" >&2; usage >&2; exit 2 ;;
  esac
done

for value in "$STARTUP_TIMEOUT_SEC" "$FRESHNESS_SEC" "$HEALTH_FAILURE_LIMIT"; do
  [[ "$value" =~ ^[1-9][0-9]*$ ]] || { printf 'timing limits must be positive integers\n' >&2; exit 2; }
done
[[ "$MAX_RESTARTS" =~ ^[0-9]+$ ]] || { printf 'max-restarts must be non-negative\n' >&2; exit 2; }
[[ -f "$CONFIG" ]] || { printf 'configuration is missing: %s\n' "$CONFIG" >&2; exit 78; }
[[ -x "$RUNTIME_BINARY" ]] || { printf 'runtime binary is missing: %s\n' "$RUNTIME_BINARY" >&2; exit 78; }
[[ -x "$RESEARCH_BINARY" ]] || { printf 'research binary is missing: %s\n' "$RESEARCH_BINARY" >&2; exit 78; }
[[ -x "$JOINT_BINARY" ]] || { printf 'joint binary is missing: %s\n' "$JOINT_BINARY" >&2; exit 78; }
"$RUNTIME_BINARY" ten-minute-pricing-source --help >/dev/null 2>&1 || {
  printf 'runtime binary does not support ten-minute pricing source: %s\n' "$RUNTIME_BINARY" >&2
  exit 78
}
"$RESEARCH_BINARY" ten-minute-path-risk oos-raw-v2 --help >/dev/null 2>&1 || {
  printf 'research binary does not support Path Risk RAW OOS: %s\n' "$RESEARCH_BINARY" >&2
  exit 78
}
[[ -f "$M2_DIR/m2_future_oos_state_v2.json" ]] || { printf 'M2 identity is missing: %s\n' "$M2_DIR" >&2; exit 78; }
[[ -f "$M2_DIR/models/m2_z_only.v2.json" && -f "$M2_DIR/models/m3_distance_shadow.v2.json" ]] || { printf 'M2/M3 frozen models are missing\n' >&2; exit 78; }
[[ -d "$PATH_CANDIDATE_DIR" ]] || { printf 'Path Risk candidate is missing: %s\n' "$PATH_CANDIDATE_DIR" >&2; exit 78; }

if [[ "$VALIDATE_ONLY" == "1" ]]; then
  printf '[验证] 最小联合实时管道路径有效 · RESEARCH ONLY · NO TRADE\n'
  exit 0
fi

HEALTH_URL="http://${BIND}/v1/liquidity/health"
SNAPSHOT_URL="http://${BIND}/v1/liquidity/snapshot"
PRICING_LOCK="${PRICING_DATABASE}.runtime.lock"
M2_LOCK="$M2_DIR/m2_shadow_runtime_v1.lock"
PATH_LOCK="$PATH_DIR/path_risk_v2_oos_runtime_v2.lock"
mkdir -p "$RUNTIME_ROOT/logs" "$JOINT_DIR"

health_ready() { curl --silent --show-error --fail --max-time 3 "$HEALTH_URL" >/dev/null 2>&1; }
file_age_sec() {
  local modified now
  modified="$(stat -f '%m' "$1" 2>/dev/null || stat -c '%Y' "$1" 2>/dev/null)" || return 1
  now="$(date +%s)"
  printf '%s\n' "$((now - modified))"
}
file_is_fresh() {
  local age
  age="$(file_age_sec "$1" 2>/dev/null)" || return 1
  ((age <= FRESHNESS_SEC))
}
wait_for_file() {
  local path="$1" waited=0
  while [[ ! -f "$path" ]]; do
    ((waited < STARTUP_TIMEOUT_SEC)) || return 1
    sleep 1
    waited=$((waited + 1))
  done
}
wait_for_fresh_file() {
  local path="$1" watched_pid="${2:-}" label="${3:-上游文件}" detail_log="${4:-}" waited=0
  local detail=""
  while ! file_is_fresh "$path"; do
    if [[ -n "$watched_pid" ]] && ! process_is_running "$watched_pid"; then
      return 2
    fi
    ((waited < STARTUP_TIMEOUT_SEC)) || return 1
    if ((waited % 10 == 0)); then
      if [[ -n "$detail_log" && -s "$detail_log" ]]; then
        detail="$(tail -n 1 "$detail_log" 2>/dev/null || true)"
      fi
      printf '[预热] %s · 已等待=%ss/%ss%s\n' \
        "$label" "$waited" "$STARTUP_TIMEOUT_SEC" \
        "${detail:+ · 当前=${detail}}"
    fi
    sleep 1
    waited=$((waited + 1))
  done
}

start_liquidity() {
  local liquidity_log="$RUNTIME_ROOT/logs/ten_minute_joint_live_liquidity.log"
  if health_ready; then
    printf '[复用] Liquidity · %s\n' "$HEALTH_URL"
    return
  fi
  if ! rotate_bounded_log \
    "$liquidity_log" \
    "$LIQUIDITY_TEXT_LOG_MAX_BYTES" \
    "$LIQUIDITY_TEXT_LOG_RETENTION"; then
    printf '[失败] 旧Liquidity文本日志轮转失败 · %s\n' "$liquidity_log" >&2
    return 1
  fi
  TRADING_RUNTIME_ROOT="$RUNTIME_ROOT" "$RUNTIME_BINARY" liquidity-serve \
    --config "$CONFIG" --bind "$BIND" --interval-ms 500 \
    >"$liquidity_log" 2>&1 &
  LIQUIDITY_PID=$!; LIQUIDITY_OWNED="1"
  local waited=0
  while ! health_ready; do
    process_is_running "$LIQUIDITY_PID" || return 1
    ((waited < STARTUP_TIMEOUT_SEC)) || return 1
    sleep 1; waited=$((waited + 1))
  done
  printf '[启动] Liquidity 最小事实源 · pid=%s\n' "$LIQUIDITY_PID"
}

start_pricing() {
  local takeover_stale="0"
  if single_instance_lock_is_live "$PRICING_LOCK" "scripts/start_ten_minute_pricing_source.sh"; then
    if file_is_fresh "$SAMPLES"; then
      printf '[复用] 十分钟定价样本生产器\n'
      return
    fi
    printf '[恢复] 定价样本流陈旧 age=%ss · 接管已验证旧记录器\n' \
      "$(file_age_sec "$SAMPLES" 2>/dev/null || printf '%s' 'N/A')" >&2
    takeover_stale="1"
  fi
  if [[ "$takeover_stale" == "1" ]]; then
    TRADING_RUNTIME_ROOT="$RUNTIME_ROOT" bash "$ROOT_DIR/scripts/start_ten_minute_pricing_source.sh" \
      --binary "$RUNTIME_BINARY" --config "$CONFIG" --liquidity-url "$SNAPSHOT_URL" \
      --database "$PRICING_DATABASE" --takeover-stale \
      >"$RUNTIME_ROOT/logs/ten_minute_joint_live_pricing.log" 2>&1 &
  else
    TRADING_RUNTIME_ROOT="$RUNTIME_ROOT" bash "$ROOT_DIR/scripts/start_ten_minute_pricing_source.sh" \
      --binary "$RUNTIME_BINARY" --config "$CONFIG" --liquidity-url "$SNAPSHOT_URL" \
      --database "$PRICING_DATABASE" \
      >"$RUNTIME_ROOT/logs/ten_minute_joint_live_pricing.log" 2>&1 &
  fi
  PRICING_PID=$!; PRICING_OWNED="1"
  printf '[启动] 十分钟定价样本生产器 · pid=%s\n' "$PRICING_PID"
}

start_m2() {
  if single_instance_lock_is_live "$M2_LOCK" "scripts/start_ten_minute_m2_shadow.sh"; then
    printf '[复用] M2/M3 live shadow\n'; return
  fi
  TRADING_RUNTIME_ROOT="$RUNTIME_ROOT" bash "$ROOT_DIR/scripts/start_ten_minute_m2_shadow.sh" \
    --binary "$RESEARCH_BINARY" --samples "$SAMPLES" --output-dir "$M2_DIR" \
    >"$RUNTIME_ROOT/logs/ten_minute_joint_live_m2.log" 2>&1 &
  M2_PID=$!; M2_OWNED="1"
  printf '[启动] M2/M3 live shadow · pid=%s\n' "$M2_PID"
}

start_path() {
  if single_instance_lock_is_live "$PATH_LOCK" "scripts/start_ten_minute_path_risk_v2_future_oos.sh"; then
    printf '[复用] Path Risk V2 RAW OOS\n'; return
  fi
  TRADING_RUNTIME_ROOT="$RUNTIME_ROOT" bash "$ROOT_DIR/scripts/start_ten_minute_path_risk_v2_future_oos.sh" \
    --binary "$RESEARCH_BINARY" --candidate-dir "$PATH_CANDIDATE_DIR" \
    --feature-tape "$PATH_FEATURE_TAPE" --settlement-tape "$PATH_SETTLEMENT_TAPE" \
    --output-dir "$PATH_DIR" \
    >"$RUNTIME_ROOT/logs/ten_minute_joint_live_path.log" 2>&1 &
  PATH_PID=$!; PATH_OWNED="1"
  printf '[启动] Path Risk V2 RAW OOS · pid=%s\n' "$PATH_PID"
}

start_joint() {
  bash "$ROOT_DIR/scripts/start_ten_minute_joint_shadow.sh" \
    --binary "$JOINT_BINARY" --m2-dir "$M2_DIR" --path-risk-dir "$PATH_DIR" \
    --output-dir "$JOINT_DIR" --interval-sec 5 &
  JOINT_PID=$!
  printf '[启动] M2/M3 + Path Risk 联合观察 · pid=%s\n' "$JOINT_PID"
}

consume_restart_budget() {
  local label="$1"
  if ((RESTARTS >= MAX_RESTARTS)); then
    printf '[失败] %s 退出且已达到重启上限=%s\n' "$label" "$MAX_RESTARTS" >&2
    return 1
  fi
  RESTARTS=$((RESTARTS + 1))
  printf '[恢复] 重启 %s · budget=%s/%s\n' "$label" "$RESTARTS" "$MAX_RESTARTS" >&2
}

cleanup() {
  local status="${1:-$?}"
  trap - EXIT INT TERM
  [[ -n "$JOINT_PID" ]] && stop_process_tree "$JOINT_PID" 5
  [[ "$PATH_OWNED" == "1" && -n "$PATH_PID" ]] && stop_process_tree "$PATH_PID" 5
  [[ "$M2_OWNED" == "1" && -n "$M2_PID" ]] && stop_process_tree "$M2_PID" 5
  [[ "$PRICING_OWNED" == "1" && -n "$PRICING_PID" ]] && stop_process_tree "$PRICING_PID" 5
  [[ "$LIQUIDITY_OWNED" == "1" && -n "$LIQUIDITY_PID" ]] && stop_process_tree "$LIQUIDITY_PID" 20
  exit "$status"
}
trap 'cleanup $?' EXIT
trap 'cleanup 130' INT
trap 'cleanup 143' TERM

start_liquidity
start_pricing
wait_for_file "$SAMPLES" || {
  printf '[失败] 定价样本文件未出现，查看 %s\n' \
    "$RUNTIME_ROOT/logs/ten_minute_joint_live_pricing.log" >&2
  exit 1
}
if ! file_is_fresh "$SAMPLES"; then
  printf '[预热] 定价样本预热中 · 盘口质量门禁不会阻断其他联合组件\n'
fi
start_m2
wait_for_file "$PATH_FEATURE_TAPE" || { printf '[失败] Path Risk 特征带未出现\n' >&2; exit 1; }
wait_for_file "$PATH_SETTLEMENT_TAPE" || { printf '[失败] Path Risk 结算带未出现\n' >&2; exit 1; }
start_path
wait_for_fresh_file "$M2_DIR/m2_live_shadow_state_v1.json" || { printf '[失败] M2/M3 状态未恢复新鲜\n' >&2; exit 1; }
wait_for_fresh_file "$PATH_DIR/path_risk_v2_future_oos_state_v2.json" || { printf '[失败] Path Risk 状态未恢复新鲜\n' >&2; exit 1; }
start_joint

health_failures=0
while process_is_running "$JOINT_PID"; do
  sleep 1
  if health_ready; then health_failures=0; else health_failures=$((health_failures + 1)); fi
  if ((health_failures >= HEALTH_FAILURE_LIMIT)); then
    consume_restart_budget "Liquidity" || exit 1
    if [[ "$LIQUIDITY_OWNED" == "1" && -n "$LIQUIDITY_PID" ]]; then
      stop_process_tree "$LIQUIDITY_PID" 5
    fi
    LIQUIDITY_PID=""; LIQUIDITY_OWNED="0"
    start_liquidity || { printf '[失败] Liquidity 无法恢复\n' >&2; exit 1; }
    health_failures=0
  fi
  if [[ "$PRICING_OWNED" == "1" && -n "$PRICING_PID" ]] \
    && ! process_is_running "$PRICING_PID"; then
    consume_restart_budget "定价样本生产器" || exit 1
    PRICING_PID=""; PRICING_OWNED="0"; start_pricing
  fi
  if [[ "$M2_OWNED" == "1" && -n "$M2_PID" ]] && ! process_is_running "$M2_PID"; then
    consume_restart_budget "M2/M3" || exit 1
    M2_PID=""; M2_OWNED="0"; start_m2
  fi
  if [[ "$PATH_OWNED" == "1" && -n "$PATH_PID" ]] && ! process_is_running "$PATH_PID"; then
    consume_restart_budget "Path Risk V2" || exit 1
    PATH_PID=""; PATH_OWNED="0"; start_path
  fi
  if ! file_is_fresh "$M2_DIR/m2_live_shadow_state_v1.json" \
    || ! file_is_fresh "$PATH_DIR/path_risk_v2_future_oos_state_v2.json"; then
    printf '[失败] 联合上游状态陈旧，停止联合观察，未新增假窗口\n' >&2
    exit 1
  fi
done

wait "$JOINT_PID"
