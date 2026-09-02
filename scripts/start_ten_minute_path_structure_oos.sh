#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
RUNTIME_ROOT="${TRADING_RUNTIME_ROOT:-/Users/dongqing/trading_system}"
BINARY="${PATH_STRUCTURE_BINARY:-$RUNTIME_ROOT/target/release/ten_minute_path_structure_oos}"
LIQUIDITY_URL="${PATH_STRUCTURE_LIQUIDITY_URL:-http://127.0.0.1:8787/v1/liquidity/snapshot}"
PATH_STATE="${PATH_STRUCTURE_PATH_STATE:-$RUNTIME_ROOT/logs/ten_minute_path_risk_v2_raw_future_oos_v2/path_risk_v2_future_oos_state_v2.json}"
OUTPUT_DIR="${PATH_STRUCTURE_OUTPUT_DIR:-$RUNTIME_ROOT/logs/ten_minute_path_structure_future_oos_v1}"
INTERVAL_MS="${PATH_STRUCTURE_INTERVAL_MS:-250}"
MAXIMUM_SOURCE_AGE_MS="${PATH_STRUCTURE_MAXIMUM_SOURCE_AGE_MS:-3000}"

usage() {
  printf '%s\n' \
    "Usage: scripts/start_ten_minute_path_structure_oos.sh [options]" \
    "" \
    "  --binary PATH         Prebuilt path-structure collector" \
    "  --liquidity-url URL   Existing Liquidity snapshot endpoint" \
    "  --path-state PATH     Existing Path Risk V2 RAW state" \
    "  --output-dir PATH     Dedicated Path Structure V1 directory" \
    "  --interval-ms N       Poll interval (default: 250)" \
    "  --maximum-source-age-ms N  Liquidity freshness limit (default: 3000)" \
    "  --once                Run one collection cycle" \
    "  -h, --help            Show this help" \
    "" \
    "This launcher never starts or stops Liquidity, Path Risk, pricing, or trading services."
}

ONCE=0
while [[ $# -gt 0 ]]; do
  case "$1" in
    --binary) BINARY="${2:?missing value for --binary}"; shift 2 ;;
    --liquidity-url) LIQUIDITY_URL="${2:?missing value for --liquidity-url}"; shift 2 ;;
    --path-state) PATH_STATE="${2:?missing value for --path-state}"; shift 2 ;;
    --output-dir) OUTPUT_DIR="${2:?missing value for --output-dir}"; shift 2 ;;
    --interval-ms) INTERVAL_MS="${2:?missing value for --interval-ms}"; shift 2 ;;
    --maximum-source-age-ms) MAXIMUM_SOURCE_AGE_MS="${2:?missing value for --maximum-source-age-ms}"; shift 2 ;;
    --once) ONCE=1; shift ;;
    -h|--help) usage; exit 0 ;;
    *) printf 'unknown option: %s\n' "$1" >&2; usage >&2; exit 2 ;;
  esac
done

[[ "$INTERVAL_MS" =~ ^[1-9][0-9]*$ ]] || { printf 'interval-ms must be positive\n' >&2; exit 2; }
[[ "$MAXIMUM_SOURCE_AGE_MS" =~ ^[1-9][0-9]*$ ]] || { printf 'maximum-source-age-ms must be positive\n' >&2; exit 2; }
[[ -x "$BINARY" ]] || { printf 'Path Structure binary is missing: %s\n' "$BINARY" >&2; exit 78; }
[[ -f "$PATH_STATE" ]] || { printf 'Path Risk V2 state is missing: %s\n' "$PATH_STATE" >&2; exit 78; }

args=(
  --liquidity-url "$LIQUIDITY_URL"
  --path-state "$PATH_STATE"
  --output-dir "$OUTPUT_DIR"
  --interval-ms "$INTERVAL_MS"
  --maximum-source-age-ms "$MAXIMUM_SOURCE_AGE_MS"
)
(( ONCE == 0 )) || args+=(--once)
exec "$BINARY" "${args[@]}"
