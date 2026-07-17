#!/usr/bin/env bash
set -euo pipefail

# Shared terminal effects: scripts/lib/terminal_ui.sh
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "${SCRIPT_DIR}/lib/terminal_ui.sh"

CONFIG_PATH="config.yaml"
BIND_ADDR="127.0.0.1:8787"
INTERVAL_MS="500"
STARTUP_TIMEOUT_SECS="${STARTUP_TIMEOUT_SECS:-30}"
CACHE_REFRESH_INTERVAL_SEC="${CACHE_REFRESH_INTERVAL_SEC:-30}"
WAIT_FOR_HEALTH="1"
RELEASE="0"
DRY_RUN="1"
VERBOSE="0"

usage() {
  cat <<'USAGE'
Usage:
  scripts/start_services.sh [options]

Options:
  --config PATH       Config file path. Default: config.yaml
  --bind ADDR        Liquidity service bind address. Default: 127.0.0.1:8787
  --interval-ms MS   Liquidity service refresh interval. Default: 500
  --release          Run cargo with --release
  --live             Run strategy without --dry-run
  --verbose          Show startup internals, tick logs and Rust warnings
  --no-wait          Do not wait for liquidity /health before starting strategy
  -h, --help         Show this help

Environment:
  RUST_LOG                 Default: error; --verbose uses warn
  STARTUP_TIMEOUT_SECS     Default: 30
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
    --interval-ms)
      INTERVAL_MS="${2:?missing value for --interval-ms}"
      shift 2
      ;;
    --release)
      RELEASE="1"
      shift
      ;;
    --live)
      DRY_RUN="0"
      shift
      ;;
    --verbose)
      VERBOSE="1"
      shift
      ;;
    --no-wait)
      WAIT_FOR_HEALTH="0"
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

if [[ "$VERBOSE" == "1" ]]; then
  RUST_LOG="${RUST_LOG:-warn}"
  QUIET_TICKS="${QUIET_TICKS:-0}"
else
  RUST_LOG="${RUST_LOG:-error}"
  QUIET_TICKS="${QUIET_TICKS:-1}"
fi
HEALTH_URL="http://${BIND_ADDR}/v1/liquidity/health"
LIQUIDITY_SNAPSHOT_URL="http://${BIND_ADDR}/v1/liquidity/snapshot"
MODULE_HEALTH_CACHE="logs/current_liquidity_health.json"
MODULE_SNAPSHOT_CACHE="logs/current_liquidity_snapshot.json"

CARGO_RELEASE_FLAG=""
BUILD_QUIET_FLAG="-q"
TARGET_DIR="debug"
if [[ "$RELEASE" == "1" ]]; then
  CARGO_RELEASE_FLAG="--release"
  TARGET_DIR="release"
fi
if [[ "$VERBOSE" == "1" ]]; then
  BUILD_QUIET_FLAG=""
fi
BIN_PATH="target/${TARGET_DIR}/trading_system"

LIQUIDITY_PID=""
STRATEGY_PID=""
CACHE_REFRESH_PID=""

is_running() {
  local pid="$1"
  [[ -n "$pid" ]] && kill -0 "$pid" 2>/dev/null
}

cleanup() {
  local status=$?
  trap - EXIT INT TERM

  if is_running "$STRATEGY_PID"; then
    echo "[停止] 策略服务 pid=${STRATEGY_PID}"
    kill "$STRATEGY_PID" 2>/dev/null || true
  fi
  if is_running "$LIQUIDITY_PID"; then
    echo "[停止] 盘口服务 pid=${LIQUIDITY_PID}"
    kill "$LIQUIDITY_PID" 2>/dev/null || true
  fi
  if is_running "$CACHE_REFRESH_PID"; then
    kill "$CACHE_REFRESH_PID" 2>/dev/null || true
  fi

  if [[ -n "$STRATEGY_PID" ]]; then
    wait "$STRATEGY_PID" 2>/dev/null || true
  fi
  if [[ -n "$LIQUIDITY_PID" ]]; then
    wait "$LIQUIDITY_PID" 2>/dev/null || true
  fi
  if [[ -n "$CACHE_REFRESH_PID" ]]; then
    wait "$CACHE_REFRESH_PID" 2>/dev/null || true
  fi

  exit "$status"
}

refresh_module_cache_once() {
  local health_tmp snapshot_tmp
  mkdir -p logs
  health_tmp="${MODULE_HEALTH_CACHE}.tmp.$$"
  snapshot_tmp="${MODULE_SNAPSHOT_CACHE}.tmp.$$"

  if curl -fsS --max-time 3 "$HEALTH_URL" -o "$health_tmp"; then
    mv "$health_tmp" "$MODULE_HEALTH_CACHE"
  else
    rm -f "$health_tmp" "$snapshot_tmp" "$MODULE_HEALTH_CACHE" "$MODULE_SNAPSHOT_CACHE"
    return 1
  fi

  if curl -fsS --max-time 3 "$LIQUIDITY_SNAPSHOT_URL" -o "$snapshot_tmp"; then
    mv "$snapshot_tmp" "$MODULE_SNAPSHOT_CACHE"
  else
    rm -f "$snapshot_tmp"
  fi
}

refresh_module_cache_loop() {
  while is_running "$LIQUIDITY_PID"; do
    refresh_module_cache_once >/dev/null 2>&1 || true
    sleep "$CACHE_REFRESH_INTERVAL_SEC"
  done
}

trap cleanup EXIT INT TERM

ui_logo startup

wait_for_health() {
  if ! command -v curl >/dev/null 2>&1; then
    echo "[等待] 未找到 curl，跳过健康检查"
    return 0
  fi

  local started_at now elapsed
  ui_logo warmup
  started_at="$(date +%s)"
  ui_status wait "盘口服务健康检查"

  while true; do
    if curl -fsS "$HEALTH_URL" >/dev/null 2>&1; then
      ui_status ready "盘口服务已就绪"
      return 0
    fi

    if ! is_running "$LIQUIDITY_PID"; then
      ui_logo degraded
      echo "[错误] 盘口服务在就绪前退出" >&2
      return 1
    fi

    now="$(date +%s)"
    elapsed=$((now - started_at))
    if [[ "$elapsed" -ge "$STARTUP_TIMEOUT_SECS" ]]; then
      ui_logo degraded
      echo "[错误] 等待盘口服务超过 ${STARTUP_TIMEOUT_SECS}s" >&2
      return 1
    fi

    sleep 1
  done
}

paper_settlement_csv_path() {
  local configured
  configured="$(awk '
    /^[[:space:]]*alpha_paper_settlement_csv_path:/ {
      print $2
      exit
    }
  ' "$CONFIG_PATH" 2>/dev/null || true)"
  if [[ -n "$configured" ]]; then
    echo "$configured"
  else
    echo "logs/alpha_paper_settlements_microstructure_v2.csv"
  fi
}

config_value_or_default() {
  local key="$1"
  local fallback="$2"
  local configured
  configured="$(awk -v key="$key" '
    $1 == key ":" {
      print $2
      exit
    }
  ' "$CONFIG_PATH" 2>/dev/null || true)"
  if [[ -n "$configured" ]]; then
    echo "$configured"
  else
    echo "$fallback"
  fi
}

print_existing_module_data() {
  local paper_csv
  local alpha_context_csv
  local tape_csv
  local tape_summary_csv
  local time_windows_csv
  local depth_delta_csv
  local shadow_queue_csv
  paper_csv="$(paper_settlement_csv_path)"
  alpha_context_csv="$(config_value_or_default "alpha_context_markouts_csv_path" "logs/alpha_context_markouts_v3.csv")"
  tape_csv="$(config_value_or_default "alpha_event_liquidity_tape_csv_path" "logs/alpha_event_liquidity_tape_microstructure_v2.csv")"
  tape_summary_csv="$(config_value_or_default "alpha_event_liquidity_summary_csv_path" "logs/alpha_event_liquidity_summary_microstructure_v2.csv")"
  time_windows_csv="$(config_value_or_default "microstructure_time_windows_csv_path" "logs/microstructure_time_windows_v2.csv")"
  depth_delta_csv="$(config_value_or_default "depth_delta_tape_csv_path" "logs/depth_delta_tape_v3.csv")"
  shadow_queue_csv="$(config_value_or_default "shadow_queue_orders_csv_path" "logs/shadow_queue_orders_v3.csv")"
  mkdir -p logs

  if ! command -v curl >/dev/null 2>&1; then
    ui_status wait "未找到curl，跳过盘口快照"
    if [[ "$VERBOSE" == "1" ]]; then
      echo "[模块] 纸面结算CSV：${paper_csv}"
      echo "[模块] Alpha上下文结算CSV：${alpha_context_csv}"
      echo "[模块] Alpha事件盘口Tape：${tape_csv}"
      echo "[模块] Alpha事件盘口Summary：${tape_summary_csv}"
      echo "[模块] 多窗口盘口CSV：${time_windows_csv}"
      echo "[模块] DepthDelta盘口CSV：${depth_delta_csv}"
      echo "[模块] ShadowQueue盘口CSV：${shadow_queue_csv}"
    fi
    return 0
  fi

  if [[ "$VERBOSE" == "1" ]]; then
    echo "[模块] 抓取当前盘口模块数据"
  fi
  if refresh_module_cache_once; then
    if [[ "$VERBOSE" == "1" ]]; then
      echo "[模块] health=${MODULE_HEALTH_CACHE}"
    fi
  else
    echo "[模块] health抓取失败：${HEALTH_URL}"
  fi
  if [[ "$VERBOSE" == "1" && -s "$MODULE_SNAPSHOT_CACHE" ]]; then
    echo "[模块] snapshot=${MODULE_SNAPSHOT_CACHE}"
  fi

  if command -v python3 >/dev/null 2>&1; then
    python3 - "$MODULE_HEALTH_CACHE" "$MODULE_SNAPSHOT_CACHE" "$VERBOSE" <<'PY' || true
import json
import sys
from pathlib import Path

health_path = Path(sys.argv[1])
snapshot_path = Path(sys.argv[2])
verbose = sys.argv[3] == "1"

def read_json(path):
    try:
        return json.loads(path.read_text())
    except Exception:
        return None

health = read_json(health_path)
snapshot = read_json(snapshot_path)

if verbose and isinstance(health, dict):
    print(
        "[模块] health摘要="
        f"status={health.get('status', '-')}; "
        f"high_confidence_ready={health.get('high_confidence_ready', '-')}; "
        f"missing_feeds={health.get('missing_feeds', [])}; "
        f"max_total_latency_ms={health.get('max_total_latency_ms', '-')}; "
        f"max_orderbook_age_ms={health.get('max_orderbook_age_ms', '-')}"
    )

if verbose and isinstance(snapshot, dict):
    payload = snapshot.get("snapshot") or {}
    liquidity_map = payload.get("liquidity_map") or {}
    latency = payload.get("latency") or {}
    print(
        "[模块] snapshot摘要="
        f"generated_at={snapshot.get('generated_at', '-')}; "
        f"price={liquidity_map.get('current_price', '-')}; "
        f"confidence={payload.get('data_confidence', '-')}; "
        f"execution={payload.get('is_execution_grade', '-')}; "
        f"latency_exec={latency.get('is_execution_grade', '-')}; "
        f"max_latency={latency.get('max_total_latency_ms', '-')}; "
        f"orderbook_age={latency.get('max_orderbook_age_ms', '-')}"
    )

if not verbose:
    health = health if isinstance(health, dict) else {}
    snapshot = snapshot if isinstance(snapshot, dict) else {}
    payload = snapshot.get("snapshot") or {}
    liquidity_map = payload.get("liquidity_map") or {}
    latency = payload.get("latency") or {}
    ready = health.get("high_confidence_ready") is True
    missing = health.get("missing_feeds") or []
    print(
        "[数据] 盘口=" + ("就绪" if ready else "预热")
        + f" | 价格={liquidity_map.get('current_price', '-')}"
        + f" | confidence={payload.get('data_confidence', '-')}"
        + f" | 缺失={','.join(missing) if missing else '无'}"
        + f" | 延迟={latency.get('max_total_latency_ms', '-')}ms"
    )
PY
  fi

  if [[ "$VERBOSE" == "1" ]]; then
    echo "[模块] 纸面结算CSV：${paper_csv}"
    echo "[模块] Alpha事件盘口Tape：${tape_csv}"
    echo "[模块] Alpha事件盘口Summary：${tape_summary_csv}"
    echo "[模块] 多窗口盘口CSV：${time_windows_csv}"
    echo "[模块] DepthDelta盘口CSV：${depth_delta_csv}"
    echo "[模块] ShadowQueue盘口CSV：${shadow_queue_csv}"
  fi
  if [[ -s "$paper_csv" ]]; then
    awk -F',' '
      NR > 1 {
        count += 1
        latest = $2
      }
      END {
        if (count > 0) {
          print "[记录] 纸面=" count "笔 | 最新结算=" latest
        } else {
          print "[记录] 纸面=0笔 | Alpha登记后满10分钟写入"
        }
      }
    ' "$paper_csv"
  else
    echo "[记录] 纸面=0笔 | Alpha登记后满10分钟写入"
  fi

  if [[ -s "$alpha_context_csv" ]]; then
    local alpha_rows alpha_latest alpha_mtime now_epoch alpha_age alpha_status
    alpha_rows="$(($(wc -l < "$alpha_context_csv") - 1))"
    alpha_latest="$(tail -n 1 "$alpha_context_csv" | awk -F',' '{print $4}')"
    alpha_mtime="$(stat -f %m "$alpha_context_csv" 2>/dev/null || echo 0)"
    now_epoch="$(date +%s)"
    alpha_age=$((now_epoch - alpha_mtime))
    if [[ "$alpha_age" -le 900 ]]; then
      alpha_status="recent"
    else
      alpha_status="idle_or_stale"
    fi
    echo "[记录] Alpha上下文=${alpha_rows}行 | 最新结算=${alpha_latest:-未知} | 落盘状态=${alpha_status} | 文件=${alpha_context_csv}"
  else
    echo "[记录] Alpha上下文=0行 | 落盘状态=waiting_for_first_settlement | 文件=${alpha_context_csv}"
  fi
}

exit_with_process_status() {
  local pid="$1"
  set +e
  wait "$pid"
  local status=$?
  exit "$status"
}

ui_status wait "构建 trading_system ${CARGO_RELEASE_FLAG}"
cargo build ${BUILD_QUIET_FLAG:+$BUILD_QUIET_FLAG} ${CARGO_RELEASE_FLAG:+$CARGO_RELEASE_FLAG}

ui_status info "盘口=${BIND_ADDR} | 刷新=${INTERVAL_MS}ms | 配置=${CONFIG_PATH}"
RUST_LOG="$RUST_LOG" "$BIN_PATH" \
  liquidity-serve \
  --config "$CONFIG_PATH" \
  --bind "$BIND_ADDR" \
  --interval-ms "$INTERVAL_MS" &
LIQUIDITY_PID=$!

if [[ "$WAIT_FOR_HEALTH" == "1" ]]; then
  wait_for_health
fi

ui_logo ready

print_existing_module_data

STRATEGY_ARGS=(run --config "$CONFIG_PATH" --liquidity-snapshot-url "$LIQUIDITY_SNAPSHOT_URL")
if [[ "$DRY_RUN" == "1" ]]; then
  STRATEGY_ARGS+=(--dry-run)
fi
if [[ "$VERBOSE" != "1" ]]; then
  STRATEGY_ARGS+=(--quiet-startup)
fi

ui_status info "策略=实时Alpha | dry_run=${DRY_RUN}"
ui_logo live
RUST_LOG="$RUST_LOG" QUIET_TICKS="$QUIET_TICKS" "$BIN_PATH" "${STRATEGY_ARGS[@]}" &
STRATEGY_PID=$!

ui_status ready "盘口与策略服务运行中"
refresh_module_cache_loop &
CACHE_REFRESH_PID=$!
if [[ "$VERBOSE" == "1" ]]; then
  ui_status info "盘口pid=${LIQUIDITY_PID} | 策略pid=${STRATEGY_PID} | cache_refresh=${CACHE_REFRESH_INTERVAL_SEC}s"
fi

while true; do
  if ! is_running "$LIQUIDITY_PID"; then
    echo "[退出] 盘口服务已退出"
    exit_with_process_status "$LIQUIDITY_PID"
  fi
  if ! is_running "$STRATEGY_PID"; then
    echo "[退出] 策略服务已退出"
    exit_with_process_status "$STRATEGY_PID"
  fi
  sleep 1
done
