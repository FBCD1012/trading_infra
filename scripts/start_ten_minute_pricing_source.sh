#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$ROOT_DIR/scripts/lib/process_tree.sh"
source "$ROOT_DIR/scripts/lib/single_instance.sh"
BINARY="${TRADING_SYSTEM_BIN_PATH:-$ROOT_DIR/target/release/trading_system}"
CONFIG="${TEN_MINUTE_PRICING_SOURCE_CONFIG:-$ROOT_DIR/config.yaml}"
LIQUIDITY_URL="${TEN_MINUTE_PRICING_SOURCE_LIQUIDITY_URL:-http://127.0.0.1:8787/v1/liquidity/snapshot}"
DATABASE="${TEN_MINUTE_PRICING_SOURCE_DATABASE:-$ROOT_DIR/logs/ten_minute_pricing_source_settlement.sqlite3}"
INTERVAL_MS="${TEN_MINUTE_PRICING_SOURCE_INTERVAL_MS:-500}"
STALE_AFTER_MS="${TEN_MINUTE_PRICING_SOURCE_STALE_AFTER_MS:-3000}"
ONCE="0"
TAKEOVER_STALE="0"
RUNTIME_LOCK_ACQUIRED="0"

usage() {
  printf '%s\n' \
    "Usage: scripts/start_ten_minute_pricing_source.sh [options]" \
    "" \
    "  --binary PATH          Prebuilt runtime binary" \
    "  --config PATH          Runtime configuration" \
    "  --liquidity-url URL    Existing Liquidity snapshot endpoint" \
    "  --database PATH        Dedicated recorder settlement database" \
    "  --interval-ms N        Snapshot poll interval (default: 500)" \
    "  --stale-after-ms N     Reject older snapshots (default: 3000)" \
    "  --takeover-stale       Safely replace a verified stale recorder owner" \
    "  --once                 Poll once and exit" \
    "  -h, --help             Show this help"
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --binary) BINARY="${2:?missing value for --binary}"; shift 2 ;;
    --config) CONFIG="${2:?missing value for --config}"; shift 2 ;;
    --liquidity-url) LIQUIDITY_URL="${2:?missing value for --liquidity-url}"; shift 2 ;;
    --database) DATABASE="${2:?missing value for --database}"; shift 2 ;;
    --interval-ms) INTERVAL_MS="${2:?missing value for --interval-ms}"; shift 2 ;;
    --stale-after-ms) STALE_AFTER_MS="${2:?missing value for --stale-after-ms}"; shift 2 ;;
    --takeover-stale) TAKEOVER_STALE="1"; shift ;;
    --once) ONCE="1"; shift ;;
    -h|--help) usage; exit 0 ;;
    *) printf 'unknown option: %s\n' "$1" >&2; usage >&2; exit 2 ;;
  esac
done

[[ -x "$BINARY" ]] || { printf 'runtime binary is missing: %s\n' "$BINARY" >&2; exit 78; }
[[ -f "$CONFIG" ]] || { printf 'configuration is missing: %s\n' "$CONFIG" >&2; exit 78; }
[[ "$INTERVAL_MS" =~ ^[1-9][0-9]*$ ]] || { printf 'interval-ms must be positive\n' >&2; exit 2; }
[[ "$STALE_AFTER_MS" =~ ^[1-9][0-9]*$ ]] || { printf 'stale-after-ms must be positive\n' >&2; exit 2; }
mkdir -p "$(dirname "$DATABASE")"

RUNTIME_LOCK_DIR="${TEN_MINUTE_PRICING_SOURCE_LOCK_DIR:-${DATABASE}.runtime.lock}"
lock_status=0
if [[ "$TAKEOVER_STALE" == "1" ]]; then
  replace_live_single_instance_lock \
    "$RUNTIME_LOCK_DIR" \
    "scripts/start_ten_minute_pricing_source.sh" \
    5 || lock_status=$?
else
  acquire_single_instance_lock \
    "$RUNTIME_LOCK_DIR" \
    "scripts/start_ten_minute_pricing_source.sh" || lock_status=$?
fi
if [[ "$lock_status" == "2" ]]; then
  printf 'ten-minute pricing source already has a live owner: %s\n' "$RUNTIME_LOCK_DIR" >&2
  exit 78
fi
[[ "$lock_status" == "0" ]] || exit 1
RUNTIME_LOCK_ACQUIRED="1"

release_runtime_lock() {
  if [[ "$RUNTIME_LOCK_ACQUIRED" == "1" ]]; then
    release_single_instance_lock "$RUNTIME_LOCK_DIR"
    RUNTIME_LOCK_ACQUIRED="0"
  fi
}
trap release_runtime_lock EXIT INT TERM

args=(ten-minute-pricing-source
  --config "$CONFIG"
  --liquidity-url "$LIQUIDITY_URL"
  --database "$DATABASE"
  --interval-ms "$INTERVAL_MS"
  --stale-after-ms "$STALE_AFTER_MS")
[[ "$ONCE" == "1" ]] && args+=(--once)
"$BINARY" "${args[@]}"
