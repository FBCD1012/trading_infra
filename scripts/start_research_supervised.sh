#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"
source scripts/lib/terminal_ui.sh
source scripts/lib/process_tree.sh
source scripts/lib/binance_rest_gateway.sh

CONFIG_PATH="${CONFIG_PATH:-config.yaml}"
BIND_ADDR="${BIND_ADDR:-127.0.0.1:8787}"
MAX_RESTARTS="${MAX_RESTARTS:-20}"
HEALTH_INTERVAL_SEC="${HEALTH_INTERVAL_SEC:-30}"
STARTUP_HEALTH_INTERVAL_SEC="${STARTUP_HEALTH_INTERVAL_SEC:-1}"
HEALTH_FAILURE_LIMIT="${HEALTH_FAILURE_LIMIT:-3}"
RESTART_BACKOFF_SEC="${RESTART_BACKOFF_SEC:-10}"
VERBOSE="${VERBOSE:-0}"
STATUS_FILE="${STATUS_FILE:-artifacts/research_runtime/supervisor_status.json}"
HEALTH_URL="http://${BIND_ADDR}/v1/liquidity/health"
SNAPSHOT_URL="http://${BIND_ADDR}/v1/liquidity/snapshot"
HEALTH_CACHE="logs/current_liquidity_health.json"
SNAPSHOT_CACHE="logs/current_liquidity_snapshot.json"

CHILD_PID=""
STOP_REQUESTED="0"
RESTART_COUNT="0"
HEALTH_FAILURES="0"
HEALTH_OK="false"
LAST_START=""
LAST_EXIT=""
STATUS_STATE="starting"
CLEANUP_STARTED="0"
CLEAN_EXIT_GRACE_SEC="${CLEAN_EXIT_GRACE_SEC:-40}"
EXIT_GRACE_SEC="${EXIT_GRACE_SEC:-45}"

usage() {
  cat <<'USAGE'
Usage:
  scripts/start_research_supervised.sh [options]

Options:
  --config PATH       Config file path. Default: config.yaml
  --bind ADDR         Liquidity service bind address. Default: 127.0.0.1:8787
  --max-restarts N    Maximum restarts in one supervisor session. Default: 20
  --health-sec N      Health check interval. Default: 30
  --backoff-sec N     Initial restart backoff. Default: 10
  --verbose           Keep verbose runtime output
  -h, --help          Show this help

The supervisor keeps the clean research runtime alive, writes a status file,
and restarts it after an unexpected exit or repeated health-check failure.
Press Ctrl-C to stop without restarting.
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
      HEALTH_URL="http://${BIND_ADDR}/v1/liquidity/health"
      shift 2
      ;;
    --max-restarts)
      MAX_RESTARTS="${2:?missing value for --max-restarts}"
      shift 2
      ;;
    --health-sec)
      HEALTH_INTERVAL_SEC="${2:?missing value for --health-sec}"
      shift 2
      ;;
    --backoff-sec)
      RESTART_BACKOFF_SEC="${2:?missing value for --backoff-sec}"
      shift 2
      ;;
    --verbose)
      VERBOSE="1"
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

file_mtime() {
  local path="$1"
  if [[ -f "$path" ]]; then
    stat -f %m "$path" 2>/dev/null || echo 0
  else
    echo 0
  fi
}

write_status() {
  local state="$1"
  local exit_code="$2"
  local status_tmp
  local alpha_mtime markout_mtime state_mtime health_cache_mtime snapshot_cache_mtime
  mkdir -p "$(dirname "$STATUS_FILE")"
  status_tmp="${STATUS_FILE}.tmp.$$"
  alpha_mtime="$(file_mtime logs/alpha_context_markouts_v4.csv)"
  markout_mtime="$(file_mtime logs/microstructure_markouts_v4.csv)"
  state_mtime="$(file_mtime logs/microstructure_state_samples_v4.csv)"
  health_cache_mtime="$(file_mtime "$HEALTH_CACHE")"
  snapshot_cache_mtime="$(file_mtime "$SNAPSHOT_CACHE")"
  printf '{"state":"%s","pid":%s,"restart_count":%s,"exit_code":%s,"health_ok":%s,"health_failures":%s,"last_start":"%s","last_exit":"%s","checked_at":"%s","health_cache_mtime_epoch":%s,"snapshot_cache_mtime_epoch":%s,"alpha_context_mtime_epoch":%s,"microstructure_markout_mtime_epoch":%s,"state_samples_mtime_epoch":%s}\n' \
    "$state" \
    "${CHILD_PID:-0}" \
    "$RESTART_COUNT" \
    "$exit_code" \
    "$HEALTH_OK" \
    "$HEALTH_FAILURES" \
    "$LAST_START" \
    "$LAST_EXIT" \
    "$(date -u '+%Y-%m-%dT%H:%M:%SZ')" \
    "$health_cache_mtime" \
    "$snapshot_cache_mtime" \
    "$alpha_mtime" \
    "$markout_mtime" \
    "$state_mtime" > "$status_tmp"
  mv "$status_tmp" "$STATUS_FILE"
}

refresh_health_cache() {
  local health_tmp snapshot_tmp
  mkdir -p "$(dirname "$HEALTH_CACHE")"
  health_tmp="${HEALTH_CACHE}.tmp.$$"
  snapshot_tmp="${SNAPSHOT_CACHE}.tmp.$$"

  if ! curl -fsS --max-time 3 "$HEALTH_URL" -o "$health_tmp"; then
    rm -f "$health_tmp" "$snapshot_tmp" "$HEALTH_CACHE" "$SNAPSHOT_CACHE"
    return 1
  fi
  mv "$health_tmp" "$HEALTH_CACHE"

  if curl -fsS --max-time 3 "$SNAPSHOT_URL" -o "$snapshot_tmp"; then
    mv "$snapshot_tmp" "$SNAPSHOT_CACHE"
  else
    rm -f "$snapshot_tmp"
  fi
  return 0
}

cleanup() {
  local status="${1:-$?}"
  if [[ "$CLEANUP_STARTED" == "1" ]]; then
    return
  fi
  CLEANUP_STARTED="1"
  begin_process_cleanup
  arm_force_cleanup_on_second_signal "$CHILD_PID"
  STOP_REQUESTED="1"
  request_process_stop "$CHILD_PID"
  wait_for_processes_stop "$EXIT_GRACE_SEC" "$CHILD_PID" || true
  force_and_reap_process "$CHILD_PID" "研究运行组"
  binance_rest_gateway_stop_owned
  CHILD_PID=""
  STATUS_STATE="stopped"
  write_status "$STATUS_STATE" "$status" || true
  exit "$status"
}

trap 'cleanup $?' EXIT
trap 'cleanup 130' INT
trap 'cleanup 143' TERM
ui_logo startup
export BINANCE_REST_CALLER_ID="${BINANCE_REST_CALLER_ID:-research-supervisor}"
binance_rest_gateway_ensure "$CONFIG_PATH"
ui_status info "研究监督器已启动 | 盘口=$BIND_ADDR | health=$HEALTH_URL"
write_status "$STATUS_STATE" 0

run_runtime() {
  local child_status health_sleep_sec
  LAST_START="$(date -u '+%Y-%m-%dT%H:%M:%SZ')"
  HEALTH_FAILURES="0"
  HEALTH_OK="false"
  STATUS_STATE="starting"

  clean_args=(--config "$CONFIG_PATH" --bind "$BIND_ADDR")
  if [[ "$VERBOSE" != "1" ]]; then
    clean_args+=(--quiet)
  fi
  EXIT_GRACE_SEC="$CLEAN_EXIT_GRACE_SEC" \
    VERBOSE="$VERBOSE" bash scripts/start_clean_research.sh "${clean_args[@]}" &
  CHILD_PID=$!
  write_status "$STATUS_STATE" 0

  while kill -0 "$CHILD_PID" 2>/dev/null; do
    if refresh_health_cache >/dev/null 2>&1; then
      HEALTH_OK="true"
      HEALTH_FAILURES="0"
      STATUS_STATE="running"
    else
      HEALTH_OK="false"
      HEALTH_FAILURES=$((HEALTH_FAILURES + 1))
      STATUS_STATE="health_degraded"
      if ((HEALTH_FAILURES >= HEALTH_FAILURE_LIMIT)); then
        echo "[监督] health 连续失败 ${HEALTH_FAILURES} 次，重启采集器" >&2
        kill "$CHILD_PID" 2>/dev/null || true
        break
      fi
    fi
    write_status "$STATUS_STATE" 0
    if [[ "$STATUS_STATE" == "running" ]]; then
      health_sleep_sec="$HEALTH_INTERVAL_SEC"
    else
      health_sleep_sec="$STARTUP_HEALTH_INTERVAL_SEC"
    fi
    interruptible_sleep "$health_sleep_sec"
  done

  set +e
  wait "$CHILD_PID"
  child_status=$?
  set -e
  CHILD_PID=""
  LAST_EXIT="$(date -u '+%Y-%m-%dT%H:%M:%SZ')"
  STATUS_STATE="exited"
  write_status "$STATUS_STATE" "$child_status"
  return "$child_status"
}

while [[ "$STOP_REQUESTED" == "0" ]]; do
  run_runtime || true
  [[ "$STOP_REQUESTED" == "1" ]] && break

  RESTART_COUNT=$((RESTART_COUNT + 1))
  if ((MAX_RESTARTS > 0 && RESTART_COUNT > MAX_RESTARTS)); then
    echo "[监督] 已达到最大重启次数=$MAX_RESTARTS，停止并保留状态文件=$STATUS_FILE" >&2
    STATUS_STATE="failed"
    write_status "$STATUS_STATE" 1
    exit 1
  fi

  backoff="$RESTART_BACKOFF_SEC"
  if ((backoff > 300)); then
    backoff=300
  fi
  echo "[监督] 采集器已退出，${backoff}s 后第 ${RESTART_COUNT} 次重启" >&2
  STATUS_STATE="backoff"
  write_status "$STATUS_STATE" 0
  interruptible_sleep "$backoff"
  if ((RESTART_BACKOFF_SEC < 300)); then
    RESTART_BACKOFF_SEC=$((RESTART_BACKOFF_SEC * 2))
  fi
done
