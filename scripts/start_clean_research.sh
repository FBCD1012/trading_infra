#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"
source scripts/lib/terminal_ui.sh
source scripts/lib/process_tree.sh
source scripts/lib/project_process_cleanup.sh
source scripts/lib/binance_rest_gateway.sh
export BTC_ALPHA_ROOT="$ROOT_DIR"

CONFIG_PATH="${CONFIG_PATH:-config.yaml}"
BIND_ADDR="${BIND_ADDR:-127.0.0.1:8787}"
RELEASE="${RELEASE:-1}"
VERBOSE="${VERBOSE:-0}"
EXTRA_ARGS=()
SHARED_BIN_PATH=""
SERVICE_PID=""
POLYMARKET_PID=""
CLEANUP_STARTED="0"
SERVICE_EXIT_GRACE_SEC="${SERVICE_EXIT_GRACE_SEC:-35}"
EXIT_GRACE_SEC="${EXIT_GRACE_SEC:-40}"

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

if [[ -n "${TRADING_SYSTEM_BIN_PATH:-}" ]]; then
  SHARED_BIN_PATH="$TRADING_SYSTEM_BIN_PATH"
elif [[ "$RELEASE" == "1" ]]; then
  SHARED_BIN_PATH="target/release/trading_system"
else
  SHARED_BIN_PATH="target/debug/trading_system"
fi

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
  verified_project_binary "$pid" "$ROOT_DIR"
}

stop_pid() {
  local pid="$1"
  if ! is_running "$pid"; then
    return 0
  fi
  stop_verified_project_process_tree "$pid" "$ROOT_DIR" 5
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
    project_pids="$(pgrep -f "($ROOT_DIR/)?target/(debug|release)/trading_system (liquidity-serve|run|polymarket-probability)" || true)"
    for pid in $project_pids; do
      if is_project_binary "$pid"; then
        stop_pid "$pid"
      fi
    done
  fi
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

config_section_value() {
  local section="$1"
  local key="$2"
  local fallback="$3"
  awk -v section="$section" -v key="$key" -v fallback="$fallback" '
    $0 ~ "^" section ":" { in_section=1; next }
    in_section && /^[^[:space:]]/ { exit }
    in_section && $0 ~ "^[[:space:]]+" key ":[[:space:]]*" {
      value=$0
      sub("^[[:space:]]+" key ":[[:space:]]*", "", value)
      sub(/[[:space:]]+#.*$/, "", value)
      print value
      found=1
      exit
    }
    END { if (!found) print fallback }
  ' "$CONFIG_PATH"
}

cleanup() {
  local status="${1:-$?}"
  if [[ "$CLEANUP_STARTED" == "1" ]]; then
    return
  fi
  CLEANUP_STARTED="1"
  begin_process_cleanup
  arm_force_cleanup_on_second_signal "$SERVICE_PID" "$POLYMARKET_PID"
  if is_running "$POLYMARKET_PID"; then
    ui_status info "停止 Polymarket 研究 sidecar pid=${POLYMARKET_PID}"
  fi
  request_process_stop "$SERVICE_PID"
  request_process_stop "$POLYMARKET_PID"
  wait_for_processes_stop "$EXIT_GRACE_SEC" "$SERVICE_PID" "$POLYMARKET_PID" || true
  force_and_reap_process "$SERVICE_PID" "服务运行组"
  force_and_reap_process "$POLYMARKET_PID" "Polymarket研究服务"
  binance_rest_gateway_stop_owned
  exit "$status"
}

trap 'cleanup $?' EXIT
trap 'cleanup 130' INT
trap 'cleanup 143' TERM

ui_session_header "RESEARCH SESSION" "BTCUSDT PERPETUAL | research runtime | ${CONFIG_PATH}"
ui_status info "清理旧进程 | liquidity=${BIND_ADDR}"
stop_old_project_processes
ui_status ready "旧 trading_system 进程已清理"
if [[ -n "${TRADING_SYSTEM_BIN_PATH:-}" ]]; then
  if [[ ! -x "$SHARED_BIN_PATH" ]]; then
    echo "[错误] 上层指定的 trading_system 二进制不可执行：${SHARED_BIN_PATH}" >&2
    exit 1
  fi
  ui_status info "复用上层已构建 trading_system | ${SHARED_BIN_PATH}"
else
  ui_status wait "统一构建 trading_system | release=${RELEASE}"
  if [[ "$RELEASE" == "1" ]]; then
    cargo build --release --quiet --bin trading_system
    cargo build --release --quiet --bin trading_research --features research-cli
    cargo build --release --quiet --bin binance_rest_gateway
  else
    cargo build --quiet --bin trading_system
    cargo build --quiet --bin trading_research --features research-cli
    cargo build --quiet -p trading-infra --bin binance_rest_gateway
  fi
  ui_status ready "Runtime/Research 构建完成 | binary=${SHARED_BIN_PATH}"
fi
export BINANCE_REST_CALLER_ID="${BINANCE_REST_CALLER_ID:-clean-research}"
if [[ -z "${BINANCE_REST_GATEWAY_BINARY:-}" ]]; then
  if [[ "$RELEASE" == "1" ]]; then
    BINANCE_REST_GATEWAY_BINARY="$ROOT_DIR/target/release/binance_rest_gateway"
  else
    BINANCE_REST_GATEWAY_BINARY="$ROOT_DIR/target/debug/binance_rest_gateway"
  fi
fi
binance_rest_gateway_ensure "$CONFIG_PATH"
xpa_signals_path="$(config_section_value cross_market_probability signals_csv_path logs/cross_market_probability_signals_v4.csv)"
xpa_pending_path="$(config_section_value cross_market_probability pending_path logs/cross_market_probability_pending_v1.json)"
xpa_history_seed="$(config_section_value cross_market_probability seed_fair_from_alpha_history false)"
ui_panel "POLYMARKET" starting "Public probability collector" \
  "XPA-10M research only | strict as-of | legacy prior ${xpa_history_seed}" \
  "Signals  $(ui_repo_path "$xpa_signals_path")" \
  "Pending  $(ui_repo_path "$xpa_pending_path")"

export BTC_ALPHA_PARENT_SESSION=1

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

EXIT_GRACE_SEC="$SERVICE_EXIT_GRACE_SEC" \
  TRADING_SYSTEM_BIN_PATH="$SHARED_BIN_PATH" \
  bash scripts/start_services.sh "${service_args[@]}" &
SERVICE_PID=$!

if polymarket_research_enabled && polymarket_assets_configured; then
  polymarket_args=(--config "$CONFIG_PATH")
  if [[ "$RELEASE" == "1" ]]; then
    polymarket_args+=(--release)
  fi
  TRADING_SYSTEM_BIN_PATH="$SHARED_BIN_PATH" \
    bash scripts/start_polymarket_probability.sh "${polymarket_args[@]}" &
  POLYMARKET_PID=$!
  ui_status ready "Polymarket 研究上下文已启动 | 严格 as-of 匹配 | pid=${POLYMARKET_PID}"
else
  ui_status info "Polymarket 研究上下文未启动 | 请配置 polymarket.assets 或 auto_markets"
fi

while true; do
  if ! is_running "$SERVICE_PID"; then
    wait "$SERVICE_PID"
    exit $?
  fi
  if [[ -n "$POLYMARKET_PID" ]] && ! is_running "$POLYMARKET_PID"; then
    wait "$POLYMARKET_PID"
    exit $?
  fi
  sleep 1
done
