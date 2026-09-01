#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
RUNTIME_ROOT="${TRADING_RUNTIME_ROOT:-/Users/dongqing/trading_system}"
BINARY="${JOINT_PROBABILITY_OOS_BINARY:-$ROOT_DIR/target/release/ten_minute_joint_probability_oos}"
ARTIFACT="${JOINT_PROBABILITY_ARTIFACT:-$RUNTIME_ROOT/artifacts/research_runs/ten_minute_joint_probability_v1_20260831_r1/joint_probability_artifact_v1.json}"
JOINT_DIR="${JOINT_PROBABILITY_SOURCE_DIR:-$RUNTIME_ROOT/logs/ten_minute_joint_shadow_v1}"
OUTPUT_DIR="${JOINT_PROBABILITY_OOS_DIR:-$RUNTIME_ROOT/logs/ten_minute_joint_probability_future_oos_v1}"
INTERVAL_SEC="${JOINT_PROBABILITY_OOS_INTERVAL_SEC:-1}"
ONCE="0"

usage() {
  printf '%s\n' \
    "Usage: scripts/start_ten_minute_joint_probability_oos.sh [options]" \
    "" \
    "  --binary PATH             Prebuilt OOS binary" \
    "  --artifact PATH           Frozen joint probability artifact" \
    "  --joint-shadow-dir PATH   Existing joint-shadow output" \
    "  --output-dir PATH         Dedicated Future OOS output" \
    "  --interval-sec N          Poll/display interval (default: 1)" \
    "  --once                    Update and display once" \
    "  -h, --help                Show this help" \
    "" \
    "This launcher starts only the joint probability OOS reader." \
    "It does not start Liquidity, M2/M3, PathRisk, or joint-shadow producers."
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --binary) BINARY="${2:?missing value}"; shift 2 ;;
    --artifact) ARTIFACT="${2:?missing value}"; shift 2 ;;
    --joint-shadow-dir) JOINT_DIR="${2:?missing value}"; shift 2 ;;
    --output-dir) OUTPUT_DIR="${2:?missing value}"; shift 2 ;;
    --interval-sec) INTERVAL_SEC="${2:?missing value}"; shift 2 ;;
    --once) ONCE="1"; shift ;;
    -h|--help) usage; exit 0 ;;
    *) printf 'unknown option: %s\n' "$1" >&2; usage >&2; exit 2 ;;
  esac
done

[[ "$INTERVAL_SEC" =~ ^[1-9][0-9]*$ ]] || { printf 'interval-sec must be positive\n' >&2; exit 2; }
[[ -x "$BINARY" ]] || { printf 'OOS binary is missing: %s\n' "$BINARY" >&2; exit 78; }
[[ -f "$ARTIFACT" ]] || { printf 'joint artifact is missing: %s\n' "$ARTIFACT" >&2; exit 78; }
[[ -f "$JOINT_DIR/joint_shadow_state_v1.json" ]] || { printf 'joint-shadow state is missing: %s\n' "$JOINT_DIR" >&2; exit 78; }

args=(
  --artifact "$ARTIFACT"
  --joint-shadow-dir "$JOINT_DIR"
  --output-dir "$OUTPUT_DIR"
  --interval-sec "$INTERVAL_SEC"
)
[[ "$ONCE" == "0" ]] || args+=(--once)
exec "$BINARY" "${args[@]}"
