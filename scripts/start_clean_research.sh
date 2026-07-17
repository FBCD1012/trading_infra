#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"
source scripts/lib/terminal_ui.sh

CONFIG_PATH="${CONFIG_PATH:-config.yaml}"
BIND_ADDR="${BIND_ADDR:-127.0.0.1:8787}"
RELEASE="${RELEASE:-1}"
VERBOSE="${VERBOSE:-0}"
EXTRA_ARGS=()

usage() {
  cat <<'USAGE'
Usage:
  scripts/start_clean_research.sh [options]

Options:
  --config PATH       Config file path. Default: config.yaml
  --bind ADDR         Liquidity service bind address. Default: 127.0.0.1:8787
  --debug             Use debug build instead of release build
  --quiet             Hide verbose startup internals
  --live              Pass live mode to the existing service launcher
  --no-wait           Pass no-wait mode to the existing service launcher
  -h, --help          Show this help

This wrapper stops only trading_system processes under this checkout, then
starts the clean v3 Alpha context collector in the foreground.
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
    --debug)
      RELEASE="0"
      shift
      ;;
    --quiet)
      VERBOSE="0"
      shift
      ;;
    --live|--no-wait)
      EXTRA_ARGS+=("$1")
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

port="${BIND_ADDR##*:}"

is_running() {
  local pid="$1"
  [[ -n "$pid" ]] && kill -0 "$pid" 2>/dev/null
}

project_command() {
  local pid="$1"
  ps -p "$pid" -o command= 2>/dev/null || true
}

is_project_binary() {
  local pid="$1"
  local command_line process_cwd
  command_line="$(project_command "$pid")"
  if [[ "$command_line" == *"$ROOT_DIR/target/debug/trading_system"* ]] \
    || [[ "$command_line" == *"$ROOT_DIR/target/release/trading_system"* ]]; then
    return 0
  fi
  process_cwd="$(lsof -a -p "$pid" -d cwd -Fn 2>/dev/null | sed -n 's/^n//p' | head -n 1)"
  [[ "$process_cwd" == "$ROOT_DIR" ]] \
    && [[ "$command_line" == *"target/debug/trading_system"* || "$command_line" == *"target/release/trading_system"* ]]
}

stop_pid() {
  local pid="$1"
  if ! is_running "$pid"; then
    return 0
  fi
  echo "[清理] 停止旧 trading_system pid=${pid}"
  kill "$pid" 2>/dev/null || true
  for _ in {1..20}; do
    if ! is_running "$pid"; then
      return 0
    fi
    sleep 0.25
  done
  echo "[错误] 旧 trading_system pid=${pid} 未能在 5s 内退出" >&2
  return 1
}

stop_old_project_processes() {
  local listener_pids pid command_line project_pids

  if command -v lsof >/dev/null 2>&1; then
    listener_pids="$(lsof -tiTCP:"$port" -sTCP:LISTEN 2>/dev/null || true)"
    for pid in $listener_pids; do
      command_line="$(project_command "$pid")"
      if ! is_project_binary "$pid"; then
        echo "[错误] ${BIND_ADDR} 已被其他程序占用，未执行清理：${command_line}" >&2
        return 1
      fi
    done
    for pid in $listener_pids; do
      stop_pid "$pid"
    done
  fi

  if command -v pgrep >/dev/null 2>&1; then
    project_pids="$(pgrep -f "($ROOT_DIR/)?target/(debug|release)/trading_system (liquidity-serve|run)" || true)"
    for pid in $project_pids; do
      if is_project_binary "$pid"; then
        stop_pid "$pid"
      fi
    done
  fi
}

ui_logo startup
ui_status info "清理范围=${ROOT_DIR} | 盘口=${BIND_ADDR}"
stop_old_project_processes
ui_status ready "旧 trading_system 进程已清理"
ui_status info "新 Alpha 数据文件=logs/alpha_context_markouts_v3.csv"

service_args=(--config "$CONFIG_PATH" --bind "$BIND_ADDR")
if [[ "$RELEASE" == "1" ]]; then
  service_args+=(--release)
fi
if [[ "$VERBOSE" == "1" ]]; then
  service_args+=(--verbose)
fi
if ((${#EXTRA_ARGS[@]} > 0)); then
  service_args+=("${EXTRA_ARGS[@]}")
fi

exec bash scripts/start_services.sh "${service_args[@]}"
