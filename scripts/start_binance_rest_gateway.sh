#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
RUNTIME_ROOT="${TRADING_RUNTIME_ROOT:-/Users/dongqing/trading_system}"
GATEWAY_BINARY="${BINANCE_REST_GATEWAY_BINARY:-$RUNTIME_ROOT/target/release/binance_rest_gateway}"
GATEWAY_BIND="${BINANCE_REST_GATEWAY_BIND:-127.0.0.1:18787}"

usage() {
  printf '%s\n' \
    "Usage: scripts/start_binance_rest_gateway.sh [options]" "" \
    "Starts the localhost-only shared Binance Futures/Spot REST gateway." "" \
    "  --binary PATH" "  --bind 127.0.0.1:PORT" "  -h, --help"
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --binary) GATEWAY_BINARY="${2:?missing value}"; shift 2 ;;
    --bind) GATEWAY_BIND="${2:?missing value}"; shift 2 ;;
    -h|--help) usage; exit 0 ;;
    *) printf 'unknown option: %s\n' "$1" >&2; usage >&2; exit 2 ;;
  esac
done

case "$GATEWAY_BIND" in
  127.0.0.1:*|localhost:*) ;;
  *) printf 'gateway bind must be localhost: %s\n' "$GATEWAY_BIND" >&2; exit 78 ;;
esac
[[ -x "$GATEWAY_BINARY" ]] || { printf 'gateway binary is missing: %s\n' "$GATEWAY_BINARY" >&2; exit 78; }

export BINANCE_REST_GATEWAY_BIND="$GATEWAY_BIND"
exec "$GATEWAY_BINARY"
