#!/usr/bin/env bash
set -euo pipefail

# Shared terminal effects: scripts/lib/terminal_ui.sh
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "${SCRIPT_DIR}/lib/terminal_ui.sh"
source "${SCRIPT_DIR}/lib/process_tree.sh"
ROOT_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"
export BTC_ALPHA_ROOT="$ROOT_DIR"
DASHBOARD_RENDERER="${SCRIPT_DIR}/lib/terminal_dashboard.py"

if [[ "${BTC_ALPHA_PARENT_SESSION:-0}" != "1" ]] \
  && [[ "${FBCD_DASHBOARD_CHILD:-0}" != "1" ]] \
  && terminal_dashboard_enabled; then
  if command -v python3 >/dev/null 2>&1 && [[ -r "$DASHBOARD_RENDERER" ]]; then
    exec python3 "$DASHBOARD_RENDERER" -- bash "$SCRIPT_DIR/start_services.sh" "$@"
  fi
  export FBCD_DISABLE_DASHBOARD=1
fi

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
BIN_PATH="${TRADING_SYSTEM_BIN_PATH:-target/${TARGET_DIR}/trading_system}"

LIQUIDITY_PID=""
STRATEGY_PID=""
CACHE_REFRESH_PID=""
POLYMARKET_PID=""
CLEANUP_STARTED="0"
EXIT_GRACE_SEC="${EXIT_GRACE_SEC:-35}"
POLYMARKET_REQUIRED=0
FEED_CHECK_STATE="wait"
FEED_CHECK_RESULT="CHECK"
ALPHA_CHECK_STATE="wait"
ALPHA_CHECK_RESULT="CHECK"
SETTLEMENT_CHECK_STATE="warming"
SETTLEMENT_CHECK_RESULT="WARMING"
TRACE_CHECK_STATE="wait"
TRACE_CHECK_RESULT="CHECK"
POLY_CHECK_STATE="bypass"
POLY_CHECK_RESULT="BYPASSED"

is_running() {
  local pid="$1"
  [[ -n "$pid" ]] && kill -0 "$pid" 2>/dev/null
}

polymarket_research_enabled() {
  awk '
    /^polymarket:/ { in_polymarket=1; next }
    in_polymarket && /^[^[:space:]]/ { exit }
    in_polymarket && /^[[:space:]]+research_join_enabled:[[:space:]]*true([[:space:]]*(#.*)?)?$/ { enabled=1 }
    END { exit(enabled ? 0 : 1) }
  ' "$CONFIG_PATH"
}

polymarket_assets_configured() {
  awk '
    /^polymarket:/ { in_polymarket=1; next }
    in_polymarket && /^[^[:space:]]/ { exit }
    in_polymarket && /^[[:space:]]+assets:[[:space:]]*\[[^]]+\]/ { found=1 }
    in_polymarket && /^[[:space:]]+-?[[:space:]]*asset_id:[[:space:]]*[^[:space:]#]+/ { found=1 }
    in_polymarket && /^[[:space:]]+-?[[:space:]]*event_slug_prefix:[[:space:]]*[^[:space:]#]+/ { found=1 }
    in_polymarket && /^[[:space:]]+target_discovery_enabled:[[:space:]]*true([[:space:]]*(#.*)?)?$/ { found=1 }
    END { exit(found ? 0 : 1) }
  ' "$CONFIG_PATH"
}

cleanup() {
  local status="${1:-$?}"
  if [[ "$CLEANUP_STARTED" == "1" ]]; then
    return
  fi
  CLEANUP_STARTED="1"
  begin_process_cleanup
  arm_force_cleanup_on_second_signal \
    "$CACHE_REFRESH_PID" "$STRATEGY_PID" "$LIQUIDITY_PID" "$POLYMARKET_PID"
  ui_restore_terminal

  if is_running "$STRATEGY_PID"; then
    echo "[停止] 策略服务 pid=${STRATEGY_PID}"
  fi
  if is_running "$LIQUIDITY_PID"; then
    echo "[停止] 盘口服务 pid=${LIQUIDITY_PID}"
  fi
  if is_running "$POLYMARKET_PID"; then
    echo "[停止] Poly数据服务 pid=${POLYMARKET_PID}"
  fi

  # Runtime services drain independently. Request every stop before waiting so
  # one slow recorder cannot delay another service's shutdown.
  request_process_stop "$CACHE_REFRESH_PID"
  request_process_stop "$STRATEGY_PID"
  request_process_stop "$LIQUIDITY_PID"
  request_process_stop "$POLYMARKET_PID"

  wait_for_processes_stop "$EXIT_GRACE_SEC" \
    "$CACHE_REFRESH_PID" "$STRATEGY_PID" "$LIQUIDITY_PID" "$POLYMARKET_PID" || true

  force_and_reap_process "$CACHE_REFRESH_PID" "缓存刷新任务"
  force_and_reap_process "$STRATEGY_PID" "策略服务"
  force_and_reap_process "$LIQUIDITY_PID" "盘口服务"
  force_and_reap_process "$POLYMARKET_PID" "Poly数据服务"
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
  trap 'exit 0' INT TERM HUP
  while is_running "$LIQUIDITY_PID"; do
    refresh_module_cache_once >/dev/null 2>&1 || true
    interruptible_sleep "$CACHE_REFRESH_INTERVAL_SEC"
  done
}

trap 'cleanup $?' EXIT
trap 'cleanup 130' INT
trap 'cleanup 143' TERM

if [[ "${BTC_ALPHA_PARENT_SESSION:-0}" != "1" ]] \
  && [[ "${FBCD_DASHBOARD_CHILD:-0}" != "1" ]]; then
  ui_brand_intro
fi

wait_for_health() {
  if ! command -v curl >/dev/null 2>&1; then
    echo "[等待] 未找到 curl，跳过健康检查"
    return 0
  fi

  local started_at now elapsed
  started_at="$(date +%s)"
  ui_status wait "Liquidity health check"

  while true; do
    if curl -fsS "$HEALTH_URL" >/dev/null 2>&1; then
      return 0
    fi

    if ! is_running "$LIQUIDITY_PID"; then
      ui_status error "盘口服务在就绪前退出" >&2
      return 1
    fi

    now="$(date +%s)"
    elapsed=$((now - started_at))
    if [[ "$elapsed" -ge "$STARTUP_TIMEOUT_SECS" ]]; then
      ui_status error "等待盘口服务超过 ${STARTUP_TIMEOUT_SECS}s" >&2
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
    echo "logs/alpha_paper_settlements_microstructure_v4.csv"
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
  local paper_csv alpha_context_csv tape_csv tape_summary_csv
  local time_windows_csv depth_delta_csv shadow_queue_csv
  local liquidity_fields liquidity_state liquidity_summary liquidity_detail
  local paper_summary alpha_summary alpha_detail storage_state
  paper_csv="$(paper_settlement_csv_path)"
  alpha_context_csv="$(config_value_or_default "alpha_context_markouts_csv_path" "logs/alpha_context_markouts_v4.csv")"
  tape_csv="$(config_value_or_default "alpha_event_liquidity_tape_csv_path" "logs/alpha_event_liquidity_tape_microstructure_v2.csv")"
  tape_summary_csv="$(config_value_or_default "alpha_event_liquidity_summary_csv_path" "logs/alpha_event_liquidity_summary_microstructure_v2.csv")"
  time_windows_csv="$(config_value_or_default "microstructure_time_windows_csv_path" "logs/microstructure_time_windows_v2.csv")"
  depth_delta_csv="$(config_value_or_default "depth_delta_tape_csv_path" "logs/depth_delta_tape_v3.csv")"
  shadow_queue_csv="$(config_value_or_default "shadow_queue_orders_csv_path" "logs/shadow_queue_orders_v3.csv")"
  mkdir -p logs

  if ! command -v curl >/dev/null 2>&1; then
    liquidity_state="degraded"
    liquidity_summary="${BIND_ADDR} | curl unavailable"
    liquidity_detail="Snapshot skipped | service process unchanged"
  else
    refresh_module_cache_once >/dev/null 2>&1 || true
    liquidity_state="warming"
    liquidity_summary="${BIND_ADDR} | snapshot unavailable"
    liquidity_detail="Waiting for depth and trade-flow context"
  fi

  if command -v python3 >/dev/null 2>&1 && [[ -s "$MODULE_HEALTH_CACHE" ]]; then
    liquidity_fields="$(python3 - "$MODULE_HEALTH_CACHE" "$MODULE_SNAPSHOT_CACHE" <<'PY'
import json
import sys
from pathlib import Path

health_path = Path(sys.argv[1])
snapshot_path = Path(sys.argv[2])

def read_json(path):
    try:
        return json.loads(path.read_text())
    except Exception:
        return None

health = read_json(health_path)
snapshot = read_json(snapshot_path)
health = health if isinstance(health, dict) else {}
snapshot = snapshot if isinstance(snapshot, dict) else {}
payload = snapshot.get("snapshot") or {}
liquidity_map = payload.get("liquidity_map") or {}
latency = payload.get("latency") or {}
ready = health.get("high_confidence_ready") is True
missing = health.get("missing_feeds") or []
state = "ready" if ready else "warming"
summary = f"price {liquidity_map.get('current_price', '-')} | {payload.get('data_confidence', '-')} confidence"
feeds = [latency.get(key) for key in ("depth", "agg_trade", "book_ticker")]
feeds = [feed for feed in feeds if isinstance(feed, dict)]
has_timing = any(feed.get("timing_v2") is not None for feed in feeds)
ages = []
for feed in feeds:
    timing = feed.get("timing_v2")
    age = feed.get("total_latency_ms") if timing is None else (
        timing.get("event_age_ms") if timing.get("schema_version") == "feed_timing.v2" else None
    )
    if age is not None:
        ages.append(age)
max_age = max(ages, default=None) if has_timing else latency.get("max_total_latency_ms")
measured = latency.get("max_total_latency_ms") if has_timing else None
detail = (
    f"missing {','.join(missing) if missing else 'none'}"
    f" | event_age {max_age if max_age is not None else '-'}ms"
    f" | measured_event_to_complete {measured if measured is not None else '-'}ms"
)
print("\t".join((state, summary, detail)))
PY
    )" || liquidity_fields=""
    if [[ -n "$liquidity_fields" ]]; then
      IFS=$'\t' read -r liquidity_state liquidity_summary liquidity_detail <<<"$liquidity_fields"
      liquidity_summary="${BIND_ADDR} | ${liquidity_summary}"
    fi
  fi
  ui_panel "LIQUIDITY" "$liquidity_state" "$liquidity_summary" "$liquidity_detail"

  if [[ "$VERBOSE" == "1" ]]; then
    echo "[模块] 纸面结算CSV：${paper_csv}"
    echo "[模块] Alpha事件盘口Tape：${tape_csv}"
    echo "[模块] Alpha事件盘口Summary：${tape_summary_csv}"
    echo "[模块] 多窗口盘口CSV：${time_windows_csv}"
    echo "[模块] DepthDelta盘口CSV：${depth_delta_csv}"
    echo "[模块] ShadowQueue盘口CSV：${shadow_queue_csv}"
  fi
  if [[ -s "$paper_csv" ]]; then
    paper_summary="$(awk -F',' '
      NR > 1 {
        count += 1
        latest = $2
      }
      END {
        if (count > 0) {
          print "Paper " count " settled | latest " latest
        } else {
          print "Paper 0 settled | first result after 10m"
        }
      }
    ' "$paper_csv")"
  else
    paper_summary="Paper 0 settled | first result after 10m"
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
      storage_state="writing"
    else
      alpha_status="idle_or_stale"
      storage_state="ready"
    fi
    alpha_summary="Alpha context ${alpha_rows} rows | ${alpha_status}"
    alpha_detail="Latest ${alpha_latest:-unknown}"
  else
    storage_state="warming"
    alpha_summary="Alpha context 0 rows | waiting for first settlement"
    alpha_detail="Markout horizon 600s"
  fi
  ui_panel "STORAGE" "$storage_state" "$alpha_summary" \
    "$paper_summary" \
    "$alpha_detail" \
    "Markouts  $(ui_repo_path "$alpha_context_csv")"
}

print_settlement_control_plane() {
  local settlement_fields settlement_state settlement_database settlement_modes
  local settlement_health settlement_trace settlement_integrity
  settlement_database="logs/settlement_control_v1.sqlite3"
  settlement_modes="ten_minute_pricing=kernel,poly_two_leg=kernel,cross_market_probability=kernel,alpha_context=kernel,alpha_paper=kernel,microstructure=kernel,crowd_entry_forecast=kernel"
  settlement_state="warming"
  settlement_health="open=waiting | journal_mode=- | quick_check=deferred | pending=0 overdue=0 retry=0 quarantined=0 unacked=0"

  if command -v python3 >/dev/null 2>&1; then
    settlement_fields="$(python3 - "$CONFIG_PATH" <<'PY'
import sqlite3
import sys
import time
from pathlib import Path

config_path = Path(sys.argv[1])
lane_names = [
    "ten_minute_pricing",
    "poly_two_leg",
    "cross_market_probability",
    "alpha_context",
    "alpha_paper",
    "microstructure",
    "crowd_entry_forecast",
]
database = "logs/settlement_control_v1.sqlite3"
modes = {lane: "kernel" for lane in lane_names}

try:
    lines = config_path.read_text().splitlines()
except Exception:
    lines = []

in_settlement = False
in_lanes = False
for raw in lines:
    line = raw.split("#", 1)[0].rstrip()
    if not line:
        continue
    indent = len(line) - len(line.lstrip())
    stripped = line.strip()
    if indent == 0:
        in_settlement = stripped == "settlement:"
        in_lanes = False
        continue
    if not in_settlement:
        continue
    if indent == 2 and stripped == "lanes:":
        in_lanes = True
        continue
    if indent == 2:
        in_lanes = False
        key, _, value = stripped.partition(":")
        if key == "database_path" and value.strip():
            database = value.strip().strip("'\"")
        continue
    if in_lanes and indent >= 4:
        key, _, value = stripped.partition(":")
        if key in modes and value.strip():
            modes[key] = value.strip().strip("'\"")

open_state = "waiting"
journal_mode = "-"
quick_check = "deferred"
pending = overdue = retry = quarantined = 0
unacked = "-"
db_path = Path(database)
if db_path.is_file():
    try:
        connection = sqlite3.connect(db_path.resolve().as_uri() + "?mode=ro", uri=True)
        open_state = "ready"
        journal_mode = connection.execute("pragma journal_mode").fetchone()[0]
        has_tasks = connection.execute(
            "select count(*) from sqlite_master where type='table' and name='settlement_tasks'"
        ).fetchone()[0] == 1
        has_results = connection.execute(
            "select count(*) from sqlite_master where type='table' and name='settlement_results'"
        ).fetchone()[0] == 1
        if has_tasks:
            now_ms = int(time.time() * 1000)
            pending = connection.execute(
                "select count(*) from settlement_tasks where state in ('registered','armed','due')"
            ).fetchone()[0]
            overdue = connection.execute(
                "select count(*) from settlement_tasks "
                "where state in ('registered','armed','due') and target_ts_ms < ?",
                (now_ms,),
            ).fetchone()[0]
            retry = connection.execute(
                "select count(*) from settlement_tasks where state='retryable_error'"
            ).fetchone()[0]
            quarantined = connection.execute(
                "select count(*) from settlement_tasks where state='quarantined'"
            ).fetchone()[0]
        if has_results:
            has_unacknowledged_index = connection.execute(
                "select exists(select 1 from sqlite_master "
                "where type='index' and name='settlement_results_unacknowledged')"
            ).fetchone()[0] == 1
            if has_unacknowledged_index:
                unacked = connection.execute(
                    "select count(*) from settlement_results where acknowledged_at_ms is null"
                ).fetchone()[0]
        connection.close()
    except Exception:
        open_state = "error"

degraded = (
    open_state == "error"
    or (journal_mode not in ("-", "wal"))
    or quick_check not in ("-", "ok", "deferred")
    or overdue > 0
    or retry > 0
    or quarantined > 0
    or (isinstance(unacked, int) and unacked > 0)
)
state = "degraded" if degraded else ("ready" if open_state == "ready" else "warming")
mode_text = ",".join(f"{lane}={modes[lane]}" for lane in lane_names)
health = (
    f"open={open_state} | journal_mode={journal_mode} | quick_check={quick_check}"
    f" | pending={pending} overdue={overdue} retry={retry}"
    f" quarantined={quarantined} unacked={unacked}"
)
print("\t".join((state, database, mode_text, health)))
PY
    )" || settlement_fields=""
    if [[ -n "$settlement_fields" ]]; then
      IFS=$'\t' read -r settlement_state settlement_database settlement_modes settlement_health <<<"$settlement_fields"
    fi
  fi

  settlement_trace="Trace: ${BIN_PATH} settlement-trace --id <settlement-or-trace-id>"
  settlement_integrity="Integrity: ${BIN_PATH} settlement-check --config ${CONFIG_PATH}"
  SETTLEMENT_CHECK_STATE="$settlement_state"
  case "$settlement_state" in
    ready) SETTLEMENT_CHECK_RESULT="READY" ;;
    degraded) SETTLEMENT_CHECK_RESULT="DEGRADED" ;;
    *) SETTLEMENT_CHECK_RESULT="WARMING" ;;
  esac
  ui_panel "SETTLEMENT" "$settlement_state" \
    "DB $(ui_repo_path "$settlement_database")" \
    "$settlement_modes" \
    "$settlement_health" \
    "$settlement_trace" \
    "$settlement_integrity"
}

exit_with_process_status() {
  local pid="$1"
  set +e
  wait "$pid"
  local status=$?
  exit "$status"
}

if [[ -n "${TRADING_SYSTEM_BIN_PATH:-}" ]]; then
  if [[ ! -x "$BIN_PATH" ]]; then
    echo "[错误] 指定的 trading_system 二进制不可执行：${BIN_PATH}" >&2
    exit 1
  fi
  ui_status info "复用已构建 trading_system | ${BIN_PATH}"
else
  ui_status wait "构建 trading_system ${CARGO_RELEASE_FLAG}"
  cargo build ${BUILD_QUIET_FLAG:+$BUILD_QUIET_FLAG} ${CARGO_RELEASE_FLAG:+$CARGO_RELEASE_FLAG}
fi

if "$BIN_PATH" --help 2>&1 | grep -q 'settlement-trace'; then
  TRACE_CHECK_STATE="ready"
  TRACE_CHECK_RESULT="ENABLED"
else
  TRACE_CHECK_STATE="error"
  TRACE_CHECK_RESULT="UNAVAILABLE"
fi

ui_status info "盘口=${BIND_ADDR} | 刷新=${INTERVAL_MS}ms | 配置=${CONFIG_PATH}"
RUST_LOG="$RUST_LOG" "$BIN_PATH" \
  liquidity-serve \
  --config "$CONFIG_PATH" \
  --bind "$BIND_ADDR" \
  --interval-ms "$INTERVAL_MS" &
LIQUIDITY_PID=$!

if [[ "$WAIT_FOR_HEALTH" == "1" ]]; then
  wait_for_health
  FEED_CHECK_STATE="ready"
  FEED_CHECK_RESULT="LINKED"
else
  FEED_CHECK_STATE="bypass"
  FEED_CHECK_RESULT="BYPASSED"
fi

print_existing_module_data
print_settlement_control_plane

if [[ "${BTC_ALPHA_PARENT_SESSION:-0}" != "1" ]] \
  && polymarket_research_enabled \
  && polymarket_assets_configured; then
  POLYMARKET_REQUIRED=1
  RUST_LOG="$RUST_LOG" "$BIN_PATH" polymarket-probability --config "$CONFIG_PATH" &
  POLYMARKET_PID=$!
  if is_running "$POLYMARKET_PID"; then
    POLY_CHECK_STATE="live"
    POLY_CHECK_RESULT="LIVE"
  else
    POLY_CHECK_STATE="error"
    POLY_CHECK_RESULT="FAILED"
  fi
fi

STRATEGY_ARGS=(run --config "$CONFIG_PATH" --liquidity-snapshot-url "$LIQUIDITY_SNAPSHOT_URL")
if [[ "$DRY_RUN" == "1" ]]; then
  STRATEGY_ARGS+=(--dry-run)
fi
if [[ "$VERBOSE" != "1" ]]; then
  STRATEGY_ARGS+=(--quiet-startup)
fi

ui_panel "ALPHA" live "BTCUSDT PERPETUAL | realtime Alpha" \
  "Mode dry-run=${DRY_RUN} | liquidity linked" \
  "Runtime decisions and 10m research remain unchanged"
RUST_LOG="$RUST_LOG" QUIET_TICKS="$QUIET_TICKS" "$BIN_PATH" "${STRATEGY_ARGS[@]}" &
STRATEGY_PID=$!

if is_running "$STRATEGY_PID"; then
  ALPHA_CHECK_STATE="live"
  ALPHA_CHECK_RESULT="ARMED"
else
  ALPHA_CHECK_STATE="error"
  ALPHA_CHECK_RESULT="FAILED"
fi

if [[ "${BTC_ALPHA_PARENT_SESSION:-0}" != "1" ]]; then
  printf '\n'
  ui_self_check "01" "MARKET FEED" "$FEED_CHECK_STATE" "$FEED_CHECK_RESULT"
  ui_self_check "02" "ALPHA CORE" "$ALPHA_CHECK_STATE" "$ALPHA_CHECK_RESULT"
  ui_self_check "03" "SETTLEMENT CORE" "$SETTLEMENT_CHECK_STATE" "$SETTLEMENT_CHECK_RESULT"
  ui_self_check "04" "TRACE SYSTEM" "$TRACE_CHECK_STATE" "$TRACE_CHECK_RESULT"
  ui_self_check "05" "POLY FEED" "$POLY_CHECK_STATE" "$POLY_CHECK_RESULT"
fi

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
  if [[ "$POLYMARKET_REQUIRED" == "1" ]] && ! is_running "$POLYMARKET_PID"; then
    echo "[退出] Poly数据服务已退出"
    exit_with_process_status "$POLYMARKET_PID"
  fi
  sleep 1
done
