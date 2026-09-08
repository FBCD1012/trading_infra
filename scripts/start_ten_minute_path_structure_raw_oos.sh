#!/usr/bin/env bash
set -euo pipefail
RUNTIME_ROOT="${TRADING_RUNTIME_ROOT:-/Users/dongqing/trading_system}"
BINARY="${PATH_STRUCTURE_BINARY:-$RUNTIME_ROOT/target/release/ten_minute_path_structure_raw_oos}"
LIQUIDITY_URL="${PATH_STRUCTURE_LIQUIDITY_URL:-http://127.0.0.1:8787/v1/liquidity/snapshot}"
OUTPUT_DIR="${PATH_STRUCTURE_OUTPUT_DIR:-$RUNTIME_ROOT/logs/ten_minute_path_structure_raw_future_oos_v2}"
INTERVAL_MS="${PATH_STRUCTURE_INTERVAL_MS:-250}"
MAXIMUM_SOURCE_AGE_MS="${PATH_STRUCTURE_MAXIMUM_SOURCE_AGE_MS:-3000}"
REQUEST_TIMEOUT_MS="${PATH_STRUCTURE_REQUEST_TIMEOUT_MS:-5000}"
ONCE=0
usage() {
  printf '%s\n' "Usage: scripts/start_ten_minute_path_structure_raw_oos.sh [options]" "" \
    "Path Structure RAW V2 component launcher; requires ready Liquidity." \
    "  --binary PATH" "  --liquidity-url URL" "  --output-dir PATH" \
    "  --interval-ms N" "  --maximum-source-age-ms N" "  --request-timeout-ms N" \
    "  --once" "  -h, --help"
}
while [[ $# -gt 0 ]]; do
  case "$1" in
    --binary) BINARY="${2:?missing value}"; shift 2 ;;
    --liquidity-url) LIQUIDITY_URL="${2:?missing value}"; shift 2 ;;
    --output-dir) OUTPUT_DIR="${2:?missing value}"; shift 2 ;;
    --interval-ms) INTERVAL_MS="${2:?missing value}"; shift 2 ;;
    --maximum-source-age-ms) MAXIMUM_SOURCE_AGE_MS="${2:?missing value}"; shift 2 ;;
    --request-timeout-ms) REQUEST_TIMEOUT_MS="${2:?missing value}"; shift 2 ;;
    --once) ONCE=1; shift ;;
    -h|--help) usage; exit 0 ;;
    *) printf 'unknown option: %s\n' "$1" >&2; usage >&2; exit 2 ;;
  esac
done
[[ -x "$BINARY" ]] || { printf 'raw path binary is missing: %s\n' "$BINARY" >&2; exit 78; }
args=(--liquidity-url "$LIQUIDITY_URL" --output-dir "$OUTPUT_DIR" --interval-ms "$INTERVAL_MS" --maximum-source-age-ms "$MAXIMUM_SOURCE_AGE_MS" --request-timeout-ms "$REQUEST_TIMEOUT_MS")
((ONCE == 0)) || args+=(--once)
exec "$BINARY" "${args[@]}"
