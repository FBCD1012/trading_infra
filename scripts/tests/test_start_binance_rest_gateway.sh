#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRIPT="$ROOT_DIR/scripts/start_binance_rest_gateway.sh"
LIVE_SCRIPT="$ROOT_DIR/scripts/start_ten_minute_path_structure_live.sh"

bash -n "$SCRIPT"
bash -n "$LIVE_SCRIPT"
help="$(bash "$SCRIPT" --help)"
grep -q -- '--bind' <<<"$help"
grep -q '127.0.0.1' "$SCRIPT"
grep -q 'BINANCE_REST_GATEWAY_URL' "$LIVE_SCRIPT"
grep -q 'binance_proxy_url' "$LIVE_SCRIPT"
grep -q 'BINANCE_REST_PROXY_URL' "$LIVE_SCRIPT"
grep -q 'BINANCE_REST_PROXY_URL' "$ROOT_DIR/crates/trading-infra/src/bin/binance_rest_gateway.rs"
grep -q '/v1/health' "$LIVE_SCRIPT"
grep -q 'GATEWAY_OWNED' "$LIVE_SCRIPT"
grep -q 'stop_process_tree "$GATEWAY_PID"' "$LIVE_SCRIPT"
