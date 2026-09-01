#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
RUNTIME_ROOT="${TRADING_RUNTIME_ROOT:-/Users/dongqing/trading_system}"
BINARY="${JOINT_SHADOW_BINARY:-$ROOT_DIR/target/release/ten_minute_joint_shadow}"
M2_DIR="${JOINT_SHADOW_M2_DIR:-$RUNTIME_ROOT/logs/ten_minute_m2_future_oos_v3}"
PATH_DIR="${JOINT_SHADOW_PATH_DIR:-$RUNTIME_ROOT/logs/ten_minute_path_risk_v2_raw_future_oos_v2}"
OUTPUT_DIR="${JOINT_SHADOW_OUTPUT_DIR:-$RUNTIME_ROOT/logs/ten_minute_joint_shadow_v1}"
INTERVAL_SEC="${JOINT_SHADOW_INTERVAL_SEC:-5}"
WALL_V2_ENDPOINT="${JOINT_SHADOW_WALL_V2_ENDPOINT:-http://127.0.0.1:8787/v2/liquidity/snapshot}"
WALL_V2_TIMEOUT_MS="${JOINT_SHADOW_WALL_V2_TIMEOUT_MS:-250}"
ONCE="0"

usage() {
  printf '%s\n' \
    "Usage: scripts/start_ten_minute_joint_shadow.sh [options]" \
    "" \
    "  --binary PATH        Prebuilt standalone joint-shadow binary" \
    "  --m2-dir PATH        Existing M2/M3 live-shadow directory" \
    "  --path-risk-dir PATH Existing raw-only Path Risk V2 directory" \
    "  --output-dir PATH    Dedicated joint-shadow output directory" \
    "  --interval-sec N     Joint-state refresh interval (default: 5)" \
    "  --wall-v2-endpoint URL  Internal Wall V2 snapshot endpoint" \
    "  --wall-v2-timeout-ms N  Internal Wall V2 timeout (default: 250)" \
    "  --once               Update/display once and exit" \
    "  -h, --help           Show this help"
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --binary) BINARY="${2:?missing value for --binary}"; shift 2 ;;
    --m2-dir) M2_DIR="${2:?missing value for --m2-dir}"; shift 2 ;;
    --path-risk-dir) PATH_DIR="${2:?missing value for --path-risk-dir}"; shift 2 ;;
    --output-dir) OUTPUT_DIR="${2:?missing value for --output-dir}"; shift 2 ;;
    --interval-sec) INTERVAL_SEC="${2:?missing value for --interval-sec}"; shift 2 ;;
    --wall-v2-endpoint) WALL_V2_ENDPOINT="${2:?missing value for --wall-v2-endpoint}"; shift 2 ;;
    --wall-v2-timeout-ms) WALL_V2_TIMEOUT_MS="${2:?missing value for --wall-v2-timeout-ms}"; shift 2 ;;
    --once) ONCE="1"; shift ;;
    -h|--help) usage; exit 0 ;;
    *) printf 'unknown option: %s\n' "$1" >&2; usage >&2; exit 2 ;;
  esac
done

[[ "$INTERVAL_SEC" =~ ^[1-9][0-9]*$ ]] || { printf 'interval-sec must be positive\n' >&2; exit 2; }
[[ "$WALL_V2_TIMEOUT_MS" =~ ^[1-9][0-9]*$ ]] || { printf 'wall-v2-timeout-ms must be positive\n' >&2; exit 2; }
[[ -x "$BINARY" ]] || { printf 'joint-shadow binary is missing: %s\n' "$BINARY" >&2; exit 78; }
[[ -f "$M2_DIR/m2_live_shadow_state_v1.json" ]] || { printf 'M2/M3 live state is missing: %s\n' "$M2_DIR" >&2; exit 78; }
[[ -f "$PATH_DIR/path_risk_v2_future_oos_state_v2.json" ]] || { printf 'raw Path Risk V2 state is missing: %s\n' "$PATH_DIR" >&2; exit 78; }

args=(--m2-dir "$M2_DIR" --path-risk-dir "$PATH_DIR" --output-dir "$OUTPUT_DIR" --interval-sec "$INTERVAL_SEC" --wall-v2-endpoint "$WALL_V2_ENDPOINT" --wall-v2-timeout-ms "$WALL_V2_TIMEOUT_MS")
[[ "$ONCE" == "1" ]] && args+=(--once)
exec "$BINARY" "${args[@]}"
