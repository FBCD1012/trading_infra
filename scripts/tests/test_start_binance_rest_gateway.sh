#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRIPT="$ROOT_DIR/scripts/start_binance_rest_gateway.sh"
LIVE_SCRIPT="$ROOT_DIR/scripts/start_ten_minute_path_structure_live.sh"
HELPER="$ROOT_DIR/scripts/lib/binance_rest_gateway.sh"

bash -n "$SCRIPT"
bash -n "$LIVE_SCRIPT"
bash -n "$HELPER"
help="$(bash "$SCRIPT" --help)"
grep -q -- '--bind' <<<"$help"
grep -q '127.0.0.1' "$SCRIPT"
grep -q 'BINANCE_REST_GATEWAY_URL' "$LIVE_SCRIPT"
grep -q 'binance_proxy_url' "$HELPER"
grep -q 'BINANCE_REST_PROXY_URL' "$HELPER"
grep -q 'BINANCE_REST_PROXY_URL' "$ROOT_DIR/crates/trading-infra/src/bin/binance_rest_gateway.rs"
grep -q '/v1/health' "$HELPER"
grep -q 'binance_rest_gateway_stop_owned' "$LIVE_SCRIPT"

for launcher in \
  start_ten_minute_path_structure_live.sh \
  start_clean_research.sh \
  start_research_supervised.sh \
  start_all_strategy_research.sh \
  start_all_research.sh; do
  grep -q 'scripts/lib/binance_rest_gateway.sh' "$ROOT_DIR/scripts/$launcher"
done

grep -q 'binance_rest_gateway_ensure' "$HELPER"
grep -q 'binance_rest_gateway_stop_owned' "$HELPER"
grep -q 'protocol mismatch' "$HELPER"
grep -q 'cooling_down' "$HELPER"
grep -q 'cooldown_until_ms' "$HELPER"
grep -q 'BINANCE_REST_GATEWAY_START_LOCK' "$HELPER"
grep -q 'binance_rest_gateway_acquire_start_lock' "$HELPER"
grep -q 'binance_rest_gateway_replace_incompatible_local' "$HELPER"
grep -q 'BINANCE_REST_CALLER_ID' "$ROOT_DIR/scripts/start_clean_research.sh"
grep -q 'BINANCE_REST_CALLER_ID' "$ROOT_DIR/scripts/start_ten_minute_path_structure_live.sh"

mismatch_output="$({ ROOT_DIR="$ROOT_DIR" bash -c '
  source "$ROOT_DIR/scripts/lib/binance_rest_gateway.sh"
  curl() { printf "%s\n" "{\"protocol\":\"wrong-service\"}"; }
  BINANCE_REST_GATEWAY_URL="http://127.0.0.1:18787"
  set +e
  binance_rest_gateway_health
  code=$?
  [[ "$code" == "78" ]]
'; } 2>&1)"
grep -q 'protocol mismatch' <<<"$mismatch_output"

replacement_output="$({ ROOT_DIR="$ROOT_DIR" bash -c '
  source "$ROOT_DIR/scripts/lib/binance_rest_gateway.sh"
  probe_dir="$(mktemp -d)"
  trap '\''rm -rf "$probe_dir"'\'' EXIT
  candidate="$probe_dir/binance_rest_gateway"
  printf '\''#!/usr/bin/env bash\nprintf "binance-rest-gateway-v2\\n"\n'\'' >"$candidate"
  chmod +x "$candidate"
  BINANCE_REST_GATEWAY_BINARY="$candidate"
  BINANCE_REST_GATEWAY_BIND="127.0.0.1:18787"
  terminated=0
  lsof() { printf "4242\\n"; }
  ps() { printf "%s\\n" "$candidate"; }
  sleep() { :; }
  kill() {
    if [[ "$1" == "-TERM" && "$2" == "4242" ]]; then
      terminated=1
      printf "terminated:%s\\n" "$2"
      return 0
    fi
    if [[ "$1" == "-0" && "$2" == "4242" ]]; then
      [[ "$terminated" == "0" ]]
      return
    fi
    return 1
  }
  binance_rest_gateway_replace_incompatible_local
'; } 2>&1)"
grep -q 'terminated:4242' <<<"$replacement_output"
grep -q '已切换到当前release网关' <<<"$replacement_output"

cooldown_output="$({ ROOT_DIR="$ROOT_DIR" bash -c '
  source "$ROOT_DIR/scripts/lib/binance_rest_gateway.sh"
  curl() { printf "%s\n" "{\"cooldown_until_ms\":9999999999999,\"cooldown_reason\":\"http_418\"}"; }
  BINANCE_REST_GATEWAY_URL="http://127.0.0.1:18787"
  set +e
  binance_rest_gateway_require_ready_state
  code=$?
  [[ "$code" == "75" ]]
'; } 2>&1)"
grep -q 'cooling_down' <<<"$cooldown_output"
grep -q 'cooldown_until_ms=9999999999999' <<<"$cooldown_output"

set +e
ROOT_DIR="$ROOT_DIR" BINANCE_REST_GATEWAY_URL='http://localhost:18787@remote.example' \
  bash -c 'source "$ROOT_DIR/scripts/lib/binance_rest_gateway.sh"; binance_rest_gateway_ensure' \
  >/dev/null 2>&1
unsafe_status=$?
set -e
[[ "$unsafe_status" == "78" ]]

sleep 10 &
shared_pid=$!
ROOT_DIR="$ROOT_DIR" BINANCE_REST_GATEWAY_PID="$shared_pid" BINANCE_REST_GATEWAY_OWNED=1 \
  bash -c 'source "$ROOT_DIR/scripts/lib/binance_rest_gateway.sh"; binance_rest_gateway_stop_owned'
kill -0 "$shared_pid" 2>/dev/null
kill "$shared_pid"
wait "$shared_pid" 2>/dev/null || true
