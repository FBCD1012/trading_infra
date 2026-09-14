#!/usr/bin/env bash

# Shared lifecycle for the only process allowed to reach Binance REST.
# Source this file; do not execute it directly.

BINANCE_REST_GATEWAY_PID="${BINANCE_REST_GATEWAY_PID:-}"
BINANCE_REST_GATEWAY_OWNED="${BINANCE_REST_GATEWAY_OWNED:-0}"

binance_rest_gateway_defaults() {
  local runtime_root="${TRADING_RUNTIME_ROOT:-/Users/dongqing/trading_system}"
  BINANCE_REST_GATEWAY_BIND="${BINANCE_REST_GATEWAY_BIND:-127.0.0.1:18787}"
  BINANCE_REST_GATEWAY_URL="${BINANCE_REST_GATEWAY_URL:-http://${BINANCE_REST_GATEWAY_BIND}}"
  BINANCE_REST_GATEWAY_BINARY="${BINANCE_REST_GATEWAY_BINARY:-$runtime_root/target/release/binance_rest_gateway}"
  BINANCE_REST_GATEWAY_LOG="${BINANCE_REST_GATEWAY_LOG:-$runtime_root/logs/binance_rest_gateway.log}"
  export BINANCE_REST_GATEWAY_URL
}

binance_rest_gateway_health() {
  local health
  health="$(curl --silent --show-error --fail --max-time 3 "${BINANCE_REST_GATEWAY_URL}/v1/health" 2>/dev/null)" || return 1
  if [[ "$health" != *'"protocol":"binance-rest-gateway-v1"'* ]]; then
    printf '[失败] Binance REST gateway protocol mismatch at %s\n' "$BINANCE_REST_GATEWAY_URL" >&2
    return 78
  fi
}

binance_rest_gateway_require_ready_state() {
  local status state
  status="$(curl --silent --show-error --fail --max-time 3 "${BINANCE_REST_GATEWAY_URL}/v1/status" 2>/dev/null)" || {
    printf '[失败] Binance REST gateway status unavailable at %s\n' "$BINANCE_REST_GATEWAY_URL" >&2
    return 1
  }
  state="$(python3 -c '
import datetime, json, sys, time
s = json.load(sys.stdin)
deadline = s.get("cooldown_until_ms")
if deadline is not None and deadline > int(time.time() * 1000):
    stamp = datetime.datetime.fromtimestamp(deadline / 1000, datetime.timezone.utc).isoformat()
    reason = s.get("cooldown_reason") or "unknown"
    print(f"cooling_down|{deadline}|{stamp}|{reason}")
else:
    print("ready")
' <<<"$status")" || return 1
  if [[ "$state" == cooling_down\|* ]]; then
    IFS='|' read -r _ deadline stamp reason <<<"$state"
    printf '[冷却] Binance REST cooling_down · reason=%s · cooldown_until_ms=%s · UTC=%s\n' \
      "$reason" "$deadline" "$stamp" >&2
    return 75
  fi
}

binance_rest_gateway_proxy_from_config() {
  local config_path="${1:-}"
  [[ -n "${BINANCE_REST_PROXY_URL:-}" ]] && return 0
  [[ -n "$config_path" && -f "$config_path" ]] || return 0
  BINANCE_REST_PROXY_URL="$(awk '$1 == "binance_proxy_url:" { print $2; exit }' "$config_path")"
  BINANCE_REST_PROXY_URL="${BINANCE_REST_PROXY_URL%\"}"; BINANCE_REST_PROXY_URL="${BINANCE_REST_PROXY_URL#\"}"
  BINANCE_REST_PROXY_URL="${BINANCE_REST_PROXY_URL%\'}"; BINANCE_REST_PROXY_URL="${BINANCE_REST_PROXY_URL#\'}"
}

binance_rest_gateway_ensure() {
  local config_path="${1:-${CONFIG_PATH:-}}" startup_timeout="${2:-${BINANCE_REST_GATEWAY_STARTUP_TIMEOUT_SEC:-30}}"
  local health_status=0 waited=0 runtime_root="${TRADING_RUNTIME_ROOT:-/Users/dongqing/trading_system}"
  binance_rest_gateway_defaults
  case "$BINANCE_REST_GATEWAY_URL" in
    http://127.0.0.1:*|http://localhost:*) ;;
    *) printf '[失败] Binance REST gateway必须是本机地址：%s\n' "$BINANCE_REST_GATEWAY_URL" >&2; return 78 ;;
  esac

  binance_rest_gateway_health || health_status=$?
  if [[ "$health_status" == "0" ]]; then
    binance_rest_gateway_require_ready_state
    return $?
  fi
  [[ "$health_status" != "78" ]] || return 78
  [[ -x "$BINANCE_REST_GATEWAY_BINARY" ]] || {
    printf '[失败] Binance REST gateway binary缺失：%s\n' "$BINANCE_REST_GATEWAY_BINARY" >&2
    return 78
  }

  binance_rest_gateway_proxy_from_config "$config_path"
  mkdir -p "$(dirname "$BINANCE_REST_GATEWAY_LOG")"
  TRADING_RUNTIME_ROOT="$runtime_root" \
    BINANCE_REST_GATEWAY_BINARY="$BINANCE_REST_GATEWAY_BINARY" \
    BINANCE_REST_GATEWAY_BIND="$BINANCE_REST_GATEWAY_BIND" \
    BINANCE_REST_PROXY_URL="${BINANCE_REST_PROXY_URL:-}" \
    bash "${ROOT_DIR:?}/scripts/start_binance_rest_gateway.sh" >"$BINANCE_REST_GATEWAY_LOG" 2>&1 &
  BINANCE_REST_GATEWAY_PID=$!
  BINANCE_REST_GATEWAY_OWNED=1

  while true; do
    health_status=0
    binance_rest_gateway_health || health_status=$?
    [[ "$health_status" == "0" ]] && break
    [[ "$health_status" != "78" ]] || return 78
    kill -0 "$BINANCE_REST_GATEWAY_PID" 2>/dev/null || {
      tail -n 30 "$BINANCE_REST_GATEWAY_LOG" >&2 || true
      return 1
    }
    ((waited < startup_timeout)) || {
      printf '[失败] Binance REST gateway启动超时\n' >&2
      return 1
    }
    sleep 1
    waited=$((waited + 1))
  done
  binance_rest_gateway_require_ready_state
}

binance_rest_gateway_stop_owned() {
  [[ "$BINANCE_REST_GATEWAY_OWNED" == "1" && -n "$BINANCE_REST_GATEWAY_PID" ]] || return 0
  if declare -F stop_process_tree >/dev/null 2>&1; then
    stop_process_tree "$BINANCE_REST_GATEWAY_PID" 5
  else
    kill "$BINANCE_REST_GATEWAY_PID" 2>/dev/null || true
    wait "$BINANCE_REST_GATEWAY_PID" 2>/dev/null || true
  fi
  BINANCE_REST_GATEWAY_PID=""
  BINANCE_REST_GATEWAY_OWNED=0
}
