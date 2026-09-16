#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$ROOT_DIR/scripts/lib/process_tree.sh"

RUNTIME_ROOT="${TRADING_RUNTIME_ROOT:-/Users/dongqing/trading_system}"
CONFIG_PATH="${CONFIG_PATH:-$ROOT_DIR/config.yaml}"
BIN_ADDR="${BIND_ADDR:-127.0.0.1:8787}"
LIQUIDITY_BINARY="${PATH_RISK_V2_LIQUIDITY_BINARY:-$ROOT_DIR/target/release/trading_system}"
LIQUIDITY_INTERVAL_MS="${PATH_RISK_V2_LIQUIDITY_INTERVAL_MS:-500}"
STARTUP_TIMEOUT_SEC="${PATH_RISK_V2_STARTUP_TIMEOUT_SEC:-90}"
HEALTH_CHECK_SEC="${PATH_RISK_V2_HEALTH_CHECK_SEC:-1}"
HEALTH_FAILURE_LIMIT="${PATH_RISK_V2_HEALTH_FAILURE_LIMIT:-3}"
FEATURE_STALE_SEC="${PATH_RISK_V2_FEATURE_STALE_SEC:-900}"
FEATURE_STARTUP_GRACE_SEC="${PATH_RISK_V2_FEATURE_STARTUP_GRACE_SEC:-900}"
BINARY="${PATH_RISK_V2_OOS_BINARY:-$ROOT_DIR/target/release/trading_research}"
CANDIDATE_DIR="${PATH_RISK_V2_OOS_CANDIDATE_DIR:-$RUNTIME_ROOT/artifacts/research_runs/ten_minute_path_risk_v2_coverage_pretrain_20260824_v2}"
FEATURE_TAPE="${PATH_RISK_V2_OOS_FEATURE_TAPE:-$RUNTIME_ROOT/logs/path_risk_v2_feature_tape_v1.csv}"
SETTLEMENT_TAPE="${PATH_RISK_V2_OOS_SETTLEMENT_TAPE:-$RUNTIME_ROOT/logs/path_risk_v2_settlement_tape_v1.csv}"
OUTPUT_DIR="${PATH_RISK_V2_OOS_OUTPUT_DIR:-$RUNTIME_ROOT/logs/ten_minute_path_risk_v2_raw_future_oos_v2}"
INTERVAL_SEC="${PATH_RISK_V2_OOS_INTERVAL_SEC:-15}"

FEATURE_PRODUCER_PID=""
FEATURE_PRODUCER_OWNED="0"
OOS_PID=""

usage() {
  printf '%s\n' \
    "Usage: scripts/start_path_risk_v2_live_oos.sh [options]" \
    "" \
    "  --config PATH          Liquidity config with Path Risk V2 tape enabled" \
    "  --bind ADDR            Minimal Liquidity bind address (default: 127.0.0.1:8787)" \
    "  --liquidity-binary PATH Prebuilt trading_system release binary" \
    "  --liquidity-interval-ms N Liquidity refresh interval (default: 500)" \
    "  --startup-timeout-sec N Liquidity readiness timeout (default: 90)" \
    "  --health-check-sec N   Runtime Liquidity health interval (default: 1)" \
    "  --health-failure-limit N Consecutive failures before takeover (default: 3)" \
    "  --feature-stale-sec N  Stop when feature tape is older than N seconds (default: 900)" \
    "  --feature-startup-grace-sec N Delay freshness enforcement (default: 900)" \
    "  --binary PATH          Prebuilt trading_research release binary" \
    "  --candidate-dir PATH   Historically eligible frozen V2 candidate" \
    "  --feature-tape PATH    Live causal Path Risk V2 feature tape" \
    "  --settlement-tape PATH Live Path Risk V2 settlement tape" \
    "  --output-dir PATH      Dedicated Future OOS directory" \
    "  --interval-sec N       OOS polling interval (default: 15)" \
    "  -h, --help             Show this help"
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --config) CONFIG_PATH="${2:?missing value for --config}"; shift 2 ;;
    --bind) BIN_ADDR="${2:?missing value for --bind}"; shift 2 ;;
    --liquidity-binary) LIQUIDITY_BINARY="${2:?missing value for --liquidity-binary}"; shift 2 ;;
    --liquidity-interval-ms) LIQUIDITY_INTERVAL_MS="${2:?missing value for --liquidity-interval-ms}"; shift 2 ;;
    --startup-timeout-sec) STARTUP_TIMEOUT_SEC="${2:?missing value for --startup-timeout-sec}"; shift 2 ;;
    --health-check-sec) HEALTH_CHECK_SEC="${2:?missing value for --health-check-sec}"; shift 2 ;;
    --health-failure-limit) HEALTH_FAILURE_LIMIT="${2:?missing value for --health-failure-limit}"; shift 2 ;;
    --feature-stale-sec) FEATURE_STALE_SEC="${2:?missing value for --feature-stale-sec}"; shift 2 ;;
    --feature-startup-grace-sec) FEATURE_STARTUP_GRACE_SEC="${2:?missing value for --feature-startup-grace-sec}"; shift 2 ;;
    --binary) BINARY="${2:?missing value for --binary}"; shift 2 ;;
    --candidate-dir) CANDIDATE_DIR="${2:?missing value for --candidate-dir}"; shift 2 ;;
    --feature-tape) FEATURE_TAPE="${2:?missing value for --feature-tape}"; shift 2 ;;
    --settlement-tape) SETTLEMENT_TAPE="${2:?missing value for --settlement-tape}"; shift 2 ;;
    --output-dir) OUTPUT_DIR="${2:?missing value for --output-dir}"; shift 2 ;;
    --interval-sec) INTERVAL_SEC="${2:?missing value for --interval-sec}"; shift 2 ;;
    -h|--help) usage; exit 0 ;;
    *) printf 'unknown option: %s\n' "$1" >&2; usage >&2; exit 2 ;;
  esac
done

if [[ ! "$INTERVAL_SEC" =~ ^[1-9][0-9]*$ \
  || ! "$LIQUIDITY_INTERVAL_MS" =~ ^[1-9][0-9]*$ \
  || ! "$STARTUP_TIMEOUT_SEC" =~ ^[1-9][0-9]*$ \
  || ! "$HEALTH_CHECK_SEC" =~ ^[1-9][0-9]*$ \
  || ! "$HEALTH_FAILURE_LIMIT" =~ ^[1-9][0-9]*$ \
  || ! "$FEATURE_STALE_SEC" =~ ^[1-9][0-9]*$ \
  || ! "$FEATURE_STARTUP_GRACE_SEC" =~ ^[1-9][0-9]*$ ]]; then
  printf 'Path Risk V2 intervals and startup timeout must be positive integers\n' >&2
  exit 2
fi

cleanup() {
  local status=$?
  trap - EXIT INT TERM
  if [[ -n "$OOS_PID" ]]; then
    stop_process_tree "$OOS_PID" 5
  fi
  if [[ "$FEATURE_PRODUCER_OWNED" == "1" && -n "$FEATURE_PRODUCER_PID" ]]; then
    stop_process_tree "$FEATURE_PRODUCER_PID" 40
  fi
  exit "$status"
}

stop_from_signal() {
  exit 130
}

trap cleanup EXIT
trap stop_from_signal INT TERM

if [[ ! -f "$CONFIG_PATH" ]]; then
  printf 'Path Risk V2 Liquidity config is missing: %s\n' "$CONFIG_PATH" >&2
  exit 78
fi
if ! awk '
  /^liquidity:/ { in_liquidity=1; next }
  in_liquidity && /^[^[:space:]]/ { exit }
  in_liquidity && /^[[:space:]]+path_risk_v2_feature_tape_enabled:[[:space:]]*true([[:space:]]*(#.*)?)?$/ { enabled=1 }
  END { exit(enabled ? 0 : 1) }
' "$CONFIG_PATH"; then
  printf 'Path Risk V2 feature tape must be enabled in config: %s\n' "$CONFIG_PATH" >&2
  exit 78
fi

HEALTH_URL="http://${BIN_ADDR}/v1/liquidity/health"
FEATURE_PRODUCER_LOG="${OUTPUT_DIR}.liquidity.log"

health_ready() {
  curl --silent --show-error --fail --max-time 3 "$HEALTH_URL" >/dev/null 2>&1
}

child_job_is_running() {
  local target_pid="${1:-}"
  local running_pid
  [[ -n "$target_pid" ]] || return 1
  while read -r running_pid; do
    [[ "$running_pid" == "$target_pid" ]] && return 0
  done < <(jobs -pr)
  return 1
}

feature_tape_age_sec() {
  local modified now
  if modified="$(stat -f '%m' "$FEATURE_TAPE" 2>/dev/null)" \
    && [[ "$modified" =~ ^[0-9]+$ ]]; then
    :
  elif modified="$(stat -c '%Y' "$FEATURE_TAPE" 2>/dev/null)" \
    && [[ "$modified" =~ ^[0-9]+$ ]]; then
    :
  else
    return 1
  fi
  now="$(date +%s)"
  printf '%s\n' "$((now - modified))"
}

start_feature_producer() {
  if [[ ! -x "$LIQUIDITY_BINARY" ]]; then
    printf 'Path Risk V2 Liquidity binary is missing or not executable: %s\n' \
      "$LIQUIDITY_BINARY" >&2
    return 78
  fi
  mkdir -p "$(dirname "$FEATURE_PRODUCER_LOG")"
  printf '[启动] Path Risk V2 最小特征生产器 · Binance/Liquidity ONLY · %s\n' \
    "$BIN_ADDR"
  TRADING_RUNTIME_ROOT="$RUNTIME_ROOT" \
    "$LIQUIDITY_BINARY" liquidity-serve \
      --config "$CONFIG_PATH" \
      --bind "$BIN_ADDR" \
      --interval-ms "$LIQUIDITY_INTERVAL_MS" \
      >"$FEATURE_PRODUCER_LOG" 2>&1 &
  FEATURE_PRODUCER_PID=$!
  FEATURE_PRODUCER_OWNED="1"

  waited=0
  while ! health_ready; do
    if ! child_job_is_running "$FEATURE_PRODUCER_PID"; then
      printf 'Path Risk V2 minimal feature producer exited before ready\n' >&2
      tail -n 30 "$FEATURE_PRODUCER_LOG" >&2 || true
      wait "$FEATURE_PRODUCER_PID" 2>/dev/null || true
      FEATURE_PRODUCER_PID=""
      FEATURE_PRODUCER_OWNED="0"
      return 1
    fi
    if ((waited >= STARTUP_TIMEOUT_SEC)); then
      printf 'Path Risk V2 feature producer timed out after %ss: %s\n' \
        "$STARTUP_TIMEOUT_SEC" "$HEALTH_URL" >&2
      stop_process_tree "$FEATURE_PRODUCER_PID" 5
      FEATURE_PRODUCER_PID=""
      FEATURE_PRODUCER_OWNED="0"
      return 1
    fi
    sleep 1
    waited=$((waited + 1))
  done
  printf '[就绪] Path Risk V2 正在生成特征与结算带 · 600秒波动率预热中\n'
}

if health_ready; then
  printf '[复用] Path Risk V2 最小特征生产器已就绪 · %s\n' "$HEALTH_URL"
else
  start_feature_producer
fi

printf '[启动] Path Risk V2 RAW · 原始路径（无后置校准） · RESEARCH ONLY · NO TRADE\n'
bash "$ROOT_DIR/scripts/start_ten_minute_path_risk_v2_future_oos.sh" \
  --binary "$BINARY" \
  --candidate-dir "$CANDIDATE_DIR" \
  --feature-tape "$FEATURE_TAPE" \
  --settlement-tape "$SETTLEMENT_TAPE" \
  --output-dir "$OUTPUT_DIR" \
  --interval-sec "$INTERVAL_SEC" &
OOS_PID=$!

health_failures=0
feature_stale_recoveries=0
freshness_enforcement_after="$FEATURE_STARTUP_GRACE_SEC"
status=0
while child_job_is_running "$OOS_PID"; do
  interruptible_sleep "$HEALTH_CHECK_SEC"
  child_job_is_running "$OOS_PID" || break
  if health_ready; then
    health_failures=0
    if ((SECONDS >= freshness_enforcement_after)); then
      feature_age="$(feature_tape_age_sec || true)"
      if [[ -z "$feature_age" || "$feature_age" -gt "$FEATURE_STALE_SEC" ]]; then
        if [[ "$FEATURE_PRODUCER_OWNED" == "1" \
          && -n "$FEATURE_PRODUCER_PID" \
          && "$feature_stale_recoveries" -lt 1 ]]; then
          printf '[监督] Path Risk V2 特征带陈旧 · age=%ss；重启自有最小特征生产器\n' \
            "${feature_age:-unknown}" >&2
          stop_process_tree "$FEATURE_PRODUCER_PID" 5
          FEATURE_PRODUCER_PID=""
          FEATURE_PRODUCER_OWNED="0"
          if ! start_feature_producer; then
            printf '[失败] Path Risk V2 陈旧特征生产器恢复失败；停止 OOS，禁止空轮询\n' >&2
            status=1
            break
          fi
          feature_stale_recoveries=$((feature_stale_recoveries + 1))
          freshness_enforcement_after=$((SECONDS + FEATURE_STARTUP_GRACE_SEC))
          printf '[恢复] Path Risk V2 特征带陈旧，已重启最小特征生产器\n'
          continue
        fi
        printf '[失败] Path Risk V2 特征带长时间未更新 · age=%ss · limit=%ss；停止 OOS，禁止空轮询\n' \
          "${feature_age:-unknown}" "$FEATURE_STALE_SEC" >&2
        status=1
        break
      fi
    fi
    continue
  fi

  health_failures=$((health_failures + 1))
  printf '[监督] Liquidity health 失败 %s/%s · %s\n' \
    "$health_failures" "$HEALTH_FAILURE_LIMIT" "$HEALTH_URL" >&2
  if ((health_failures < HEALTH_FAILURE_LIMIT)); then
    continue
  fi

  printf '[接管] 上游 Liquidity 已退出，启动 Path Risk V2 最小特征生产器\n' >&2
  if [[ "$FEATURE_PRODUCER_OWNED" == "1" && -n "$FEATURE_PRODUCER_PID" ]]; then
    stop_process_tree "$FEATURE_PRODUCER_PID" 5
    FEATURE_PRODUCER_PID=""
    FEATURE_PRODUCER_OWNED="0"
  fi
  if ! start_feature_producer; then
    printf '[失败] Path Risk V2 无法恢复 Liquidity；停止 OOS，禁止空轮询\n' >&2
    status=1
    break
  fi
  health_failures=0
  printf '[恢复] Path Risk V2 实时特征生产已恢复\n'
done

if [[ "$status" -ne 0 ]]; then
  exit "$status"
fi
set +e
wait "$OOS_PID"
status=$?
set -e
OOS_PID=""
exit "$status"
