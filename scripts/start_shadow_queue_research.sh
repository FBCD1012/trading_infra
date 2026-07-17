#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"
source scripts/lib/terminal_ui.sh

CONFIG_PATH="${CONFIG_PATH:-config.yaml}"
BIND_ADDR="${BIND_ADDR:-127.0.0.1:8787}"
SUPERVISED="${SUPERVISED:-1}"
VERBOSE="${VERBOSE:-0}"
MAX_RESTARTS="${MAX_RESTARTS:-20}"
HEALTH_INTERVAL_SEC="${HEALTH_INTERVAL_SEC:-30}"
RESTART_BACKOFF_SEC="${RESTART_BACKOFF_SEC:-10}"

CHILD_PID=""

usage() {
  cat <<'USAGE'
Usage:
  scripts/start_shadow_queue_research.sh [options]

Options:
  --config PATH       Config file path. Default: config.yaml
  --bind ADDR         Liquidity service bind address. Default: 127.0.0.1:8787
  --once              Run one foreground session without automatic restart
  --verbose           Keep verbose runtime output
  --max-restarts N    Supervisor restart limit. Default: 20
  --health-sec N      Health check interval. Default: 30
  --backoff-sec N     Initial restart backoff. Default: 10
  -h, --help          Show this help

Default behavior starts the clean v3 research runtime under supervision.
It refuses to start if shadow_queue_orders_csv_path is not the v3 output.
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
    --once)
      SUPERVISED="0"
      shift
      ;;
    --verbose)
      VERBOSE="1"
      shift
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

if [[ ! -f "$CONFIG_PATH" ]]; then
  echo "[错误] 配置文件不存在：$CONFIG_PATH" >&2
  exit 1
fi

shadow_queue_path="$(awk '
  $1 == "shadow_queue_orders_csv_path:" {
    print $2
    exit
  }
' "$CONFIG_PATH")"
if [[ "$shadow_queue_path" != *"shadow_queue_orders_v3.csv" ]]; then
  echo "[错误] Shadow Queue 必须写入 v3，当前=${shadow_queue_path:-未配置}" >&2
  echo "[提示] 请在 $CONFIG_PATH 设置：shadow_queue_orders_csv_path: logs/shadow_queue_orders_v3.csv" >&2
  exit 1
fi

mkdir -p logs artifacts/research_runtime
ui_logo research
ui_status info "Shadow Queue 真实成交研究 | 输出=${shadow_queue_path} | 结算窗口=600s"
ui_status info "旧 v2 数据保留，不参与当前运行"

cleanup() {
  local status=$?
  trap - EXIT INT TERM
  if [[ -n "$CHILD_PID" ]] && kill -0 "$CHILD_PID" 2>/dev/null; then
    echo "[停止] Shadow Queue 研究进程 pid=${CHILD_PID}"
    kill "$CHILD_PID" 2>/dev/null || true
    wait "$CHILD_PID" 2>/dev/null || true
  fi
  exit "$status"
}

trap cleanup EXIT INT TERM

if [[ "$SUPERVISED" == "1" ]]; then
  ui_status info "监督模式=开启 | health=${HEALTH_INTERVAL_SEC}s | max_restarts=${MAX_RESTARTS}"
  supervisor_args=(
    --config "$CONFIG_PATH"
    --bind "$BIND_ADDR"
    --max-restarts "$MAX_RESTARTS"
    --health-sec "$HEALTH_INTERVAL_SEC"
    --backoff-sec "$RESTART_BACKOFF_SEC"
  )
  if [[ "$VERBOSE" == "1" ]]; then
    supervisor_args+=(--verbose)
  fi
  bash scripts/start_research_supervised.sh "${supervisor_args[@]}" &
else
  ui_status info "监督模式=关闭 | 单次前台研究"
  clean_args=(--config "$CONFIG_PATH" --bind "$BIND_ADDR")
  if [[ "$VERBOSE" != "1" ]]; then
    clean_args+=(--quiet)
  fi
  VERBOSE="$VERBOSE" bash scripts/start_clean_research.sh "${clean_args[@]}" &
fi
CHILD_PID=$!

wait "$CHILD_PID"
