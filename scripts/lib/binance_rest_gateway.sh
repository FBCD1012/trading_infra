#!/usr/bin/env bash

# Shared lifecycle for the only process allowed to reach Binance REST.
# Source this file; do not execute it directly.

BINANCE_REST_GATEWAY_PID="${BINANCE_REST_GATEWAY_PID:-}"
BINANCE_REST_GATEWAY_OWNED="${BINANCE_REST_GATEWAY_OWNED:-0}"
BINANCE_REST_GATEWAY_START_LOCK_OWNED=0
BINANCE_REST_GATEWAY_EXPECTED_PROTOCOL="binance-rest-gateway-v2"
BINANCE_REST_GATEWAY_COOLDOWN_UNTIL_MS=""
BINANCE_REST_GATEWAY_COOLDOWN_REASON=""

binance_rest_gateway_defaults() {
  local runtime_root="${TRADING_RUNTIME_ROOT:-/Users/dongqing/trading_system}"
  BINANCE_REST_GATEWAY_BIND="${BINANCE_REST_GATEWAY_BIND:-127.0.0.1:18787}"
  BINANCE_REST_GATEWAY_URL="${BINANCE_REST_GATEWAY_URL:-http://${BINANCE_REST_GATEWAY_BIND}}"
  BINANCE_REST_GATEWAY_BINARY="${BINANCE_REST_GATEWAY_BINARY:-$runtime_root/target/release/binance_rest_gateway}"
  BINANCE_REST_GATEWAY_LOG="${BINANCE_REST_GATEWAY_LOG:-$runtime_root/logs/binance_rest_gateway.log}"
  BINANCE_REST_GATEWAY_START_LOCK="${BINANCE_REST_GATEWAY_START_LOCK:-$runtime_root/logs/binance_rest_gateway_start.lock}"
  export BINANCE_REST_GATEWAY_URL
}

binance_rest_gateway_acquire_start_lock() {
  local timeout_sec="$1" waited=0 owner=""
  mkdir -p "$(dirname "$BINANCE_REST_GATEWAY_START_LOCK")"
  while ! mkdir "$BINANCE_REST_GATEWAY_START_LOCK" 2>/dev/null; do
    owner="$(cat "$BINANCE_REST_GATEWAY_START_LOCK/owner_pid" 2>/dev/null || true)"
    if [[ -n "$owner" ]] && ! kill -0 "$owner" 2>/dev/null; then
      rm -f "$BINANCE_REST_GATEWAY_START_LOCK/owner_pid"
      rmdir "$BINANCE_REST_GATEWAY_START_LOCK" 2>/dev/null || true
      continue
    fi
    ((waited < timeout_sec)) || return 1
    sleep 1
    waited=$((waited + 1))
  done
  printf '%s\n' "$$" >"$BINANCE_REST_GATEWAY_START_LOCK/owner_pid"
  BINANCE_REST_GATEWAY_START_LOCK_OWNED=1
}

binance_rest_gateway_release_start_lock() {
  [[ "$BINANCE_REST_GATEWAY_START_LOCK_OWNED" == "1" ]] || return 0
  rm -f "$BINANCE_REST_GATEWAY_START_LOCK/owner_pid"
  rmdir "$BINANCE_REST_GATEWAY_START_LOCK" 2>/dev/null || true
  BINANCE_REST_GATEWAY_START_LOCK_OWNED=0
}

binance_rest_gateway_health() {
  local health
  health="$(curl --silent --show-error --fail --max-time 3 "${BINANCE_REST_GATEWAY_URL}/v1/health" 2>/dev/null)" || return 1
  if [[ "$health" != *"\"protocol\":\"${BINANCE_REST_GATEWAY_EXPECTED_PROTOCOL}\""* ]]; then
    printf '[检测] Binance REST gateway protocol mismatch at %s\n' "$BINANCE_REST_GATEWAY_URL" >&2
    return 78
  fi
}

binance_rest_gateway_replace_incompatible_local() {
  local candidate_protocol port listener_pids listener_pid listener_command attempt
  [[ -x "$BINANCE_REST_GATEWAY_BINARY" ]] || {
    printf '[失败] Binance REST gateway binary缺失：%s\n' "$BINANCE_REST_GATEWAY_BINARY" >&2
    return 78
  }
  candidate_protocol="$("$BINANCE_REST_GATEWAY_BINARY" --protocol 2>/dev/null || true)"
  if [[ "$candidate_protocol" != "$BINANCE_REST_GATEWAY_EXPECTED_PROTOCOL" ]]; then
    printf '[失败] 磁盘上的Binance REST gateway仍是旧版；请先重新编译：%s\n' \
      "$BINANCE_REST_GATEWAY_BINARY" >&2
    return 78
  fi
  command -v lsof >/dev/null 2>&1 && command -v ps >/dev/null 2>&1 || {
    printf '[失败] 无法安全识别占用Binance REST gateway端口的进程\n' >&2
    return 78
  }
  port="${BINANCE_REST_GATEWAY_BIND##*:}"
  listener_pids="$(lsof -tiTCP:"$port" -sTCP:LISTEN 2>/dev/null || true)"
  [[ -n "$listener_pids" && "$listener_pids" != *$'\n'* ]] || {
    printf '[失败] 无法唯一识别不兼容的本机Binance REST gateway进程\n' >&2
    return 78
  }
  listener_pid="$listener_pids"
  listener_command="$(ps -p "$listener_pid" -o command= 2>/dev/null || true)"
  case "$listener_command" in
    "$BINANCE_REST_GATEWAY_BINARY"|"$BINANCE_REST_GATEWAY_BINARY "*) ;;
    *)
      printf '[失败] 端口%s由非托管进程占用，拒绝自动停止：%s\n' \
        "$port" "${listener_command:-unknown}" >&2
      return 78
      ;;
  esac
  printf '[切换] 停止占用端口的旧网关，改用当前release · pid=%s\n' "$listener_pid"
  kill -TERM "$listener_pid" 2>/dev/null || return 1
  for attempt in {1..50}; do
    kill -0 "$listener_pid" 2>/dev/null || break
    sleep 0.1
  done
  if kill -0 "$listener_pid" 2>/dev/null; then
    printf '[失败] 不兼容的Binance REST gateway未能正常退出 · pid=%s\n' "$listener_pid" >&2
    return 1
  fi
  printf '[启动] 已切换到当前release网关 · %s\n' "$BINANCE_REST_GATEWAY_EXPECTED_PROTOCOL"
}

binance_rest_gateway_validate_local_url() {
  python3 - "$BINANCE_REST_GATEWAY_URL" "$BINANCE_REST_GATEWAY_BIND" <<'PY'
import sys
from urllib.parse import urlsplit

url, bind = sys.argv[1:]
parsed = urlsplit(url)
try:
    port = parsed.port
except ValueError:
    raise SystemExit(1)
bind_host, separator, bind_port = bind.rpartition(":")
valid = (
    parsed.scheme == "http"
    and parsed.hostname in {"127.0.0.1", "localhost"}
    and parsed.username is None
    and parsed.password is None
    and port is not None
    and separator == ":"
    and bind_host in {"127.0.0.1", "localhost"}
    and str(port) == bind_port
    and parsed.path in {"", "/"}
    and not parsed.query
    and not parsed.fragment
)
raise SystemExit(0 if valid else 1)
PY
}

binance_rest_gateway_require_ready_state() {
  local status state
  BINANCE_REST_GATEWAY_COOLDOWN_UNTIL_MS=""
  BINANCE_REST_GATEWAY_COOLDOWN_REASON=""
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
    BINANCE_REST_GATEWAY_COOLDOWN_UNTIL_MS="$deadline"
    BINANCE_REST_GATEWAY_COOLDOWN_REASON="$reason"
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
  binance_rest_gateway_validate_local_url || {
    printf '[失败] Binance REST gateway必须是与bind一致的本机HTTP地址：%s\n' "$BINANCE_REST_GATEWAY_URL" >&2
    return 78
  }

  binance_rest_gateway_health || health_status=$?
  if [[ "$health_status" == "0" ]]; then
    binance_rest_gateway_require_ready_state
    return $?
  fi
  if [[ "$health_status" == "78" ]]; then
    if [[ "${BINANCE_REST_GATEWAY_NO_REPLACE:-0}" == "1" ]]; then
      printf '[失败] 已有共享REST网关协议不兼容；本次不替换、不发送停止信号\n' >&2
      return 78
    fi
    binance_rest_gateway_replace_incompatible_local || return $?
    health_status=1
  fi
  [[ -x "$BINANCE_REST_GATEWAY_BINARY" ]] || {
    printf '[失败] Binance REST gateway binary缺失：%s\n' "$BINANCE_REST_GATEWAY_BINARY" >&2
    return 78
  }

  binance_rest_gateway_proxy_from_config "$config_path"
  mkdir -p "$(dirname "$BINANCE_REST_GATEWAY_LOG")"
  binance_rest_gateway_acquire_start_lock "$startup_timeout" || {
    printf '[失败] Binance REST gateway启动锁等待超时\n' >&2
    return 1
  }
  health_status=0
  binance_rest_gateway_health || health_status=$?
  if [[ "$health_status" == "0" ]]; then
    binance_rest_gateway_release_start_lock
    binance_rest_gateway_require_ready_state
    return $?
  fi
  if [[ "$health_status" == "78" ]]; then
    binance_rest_gateway_release_start_lock
    return 78
  fi
  nohup env \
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
      # Another lock holder may have won the bind immediately before this process.
      if binance_rest_gateway_health; then
        break
      fi
      tail -n 30 "$BINANCE_REST_GATEWAY_LOG" >&2 || true
      binance_rest_gateway_release_start_lock
      return 1
    }
    ((waited < startup_timeout)) || {
      printf '[失败] Binance REST gateway启动超时\n' >&2
      binance_rest_gateway_release_start_lock
      return 1
    }
    sleep 1
    waited=$((waited + 1))
  done
  health_status=0
  binance_rest_gateway_require_ready_state || health_status=$?
  binance_rest_gateway_release_start_lock
  # The gateway is a machine-wide daemon. No individual research workflow owns it.
  BINANCE_REST_GATEWAY_PID=""
  BINANCE_REST_GATEWAY_OWNED=0
  return "$health_status"
}

# Opt-in launcher policy: a known REST cooldown is a wait state, not a crash.
# Requires process_tree.sh for interruptible_sleep. Never probes Binance directly.
binance_rest_gateway_wait_ready() {
  local config_path="$1" timeout="$2" status deadline now remaining waited=0 last_minute=""
  while true; do
    status=0
    binance_rest_gateway_ensure "$config_path" "$timeout" || status=$?
    if ((status == 0)); then
      if ((waited == 1)); then
        [[ ! -t 2 ]] || printf '\r\033[2K' >&2
        printf '[恢复] Binance REST冷却结束，继续启动；仍需通过行情预热\n' >&2
      fi
      return 0
    fi
    # Protocol/config/storage failures must not be hidden as cooldowns.
    ((status == 75)) || return "$status"
    [[ "$BINANCE_REST_GATEWAY_COOLDOWN_UNTIL_MS" =~ ^[0-9]+$ ]] || return 1
    waited=1
    deadline=$(((BINANCE_REST_GATEWAY_COOLDOWN_UNTIL_MS + 999) / 1000))
    last_minute=""
    while true; do
      now="$(date +%s)"
      remaining=$((deadline - now))
      ((remaining > 0)) || break
      if [[ -t 2 ]]; then
        printf '\r\033[2K[等待] REST冷却剩余%ss｜到期自动复查｜Ctrl-C退出' "$remaining" >&2
      elif [[ "$last_minute" != "$((remaining / 60))" ]]; then
        printf '[等待] REST冷却剩余%ss｜到期自动复查｜Ctrl-C退出\n' "$remaining" >&2
      fi
      last_minute="$((remaining / 60))"
      interruptible_sleep 1
    done
    [[ ! -t 2 ]] || printf '\r\033[2K' >&2
    # The shared gateway can extend the deadline. Re-read it before starting.
  done
}

binance_rest_gateway_stop_owned() {
  # Compatibility hook for launchers: a shared machine-wide gateway is deliberately persistent.
  BINANCE_REST_GATEWAY_PID=""
  BINANCE_REST_GATEWAY_OWNED=0
}
