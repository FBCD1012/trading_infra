#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BINARY="${PATH_SHAPE_BINARY_PATH:-$ROOT_DIR/target/path-shape-release/release/trading_system}"
CANDIDATE="${PATH_SHAPE_CANDIDATE_PATH:-$ROOT_DIR/artifacts/research_runs/ten_minute_path_risk_structural_sweep_v2/path_shape/path_risk_structural_v1.json}"
SAMPLES="${PATH_SHAPE_SAMPLES_PATH:-$ROOT_DIR/logs/ten_minute_pricing_samples_v4.csv}"
MARKOUTS="${PATH_SHAPE_MARKOUTS_PATH:-$ROOT_DIR/logs/ten_minute_pricing_markouts_v4.csv}"
MICROSTRUCTURE="${PATH_SHAPE_MICROSTRUCTURE_PATH:-$ROOT_DIR/logs/microstructure_state_samples_v4.csv}"
OUTPUT_DIR="${PATH_SHAPE_OUTPUT_DIR:-$ROOT_DIR/artifacts/research_runs/ten_minute_path_shape_oos_v1}"
INTERVAL_SEC="${PATH_SHAPE_INTERVAL_SEC:-5}"
ONCE="0"

usage() {
  printf '%s\n' \
    "Usage: scripts/start_path_shape_oos.sh [options]" \
    "" \
    "  --binary PATH             Prebuilt release binary" \
    "  --candidate PATH          Accepted Path-Shape candidate" \
    "  --samples PATH            Live ten-minute sample CSV" \
    "  --markouts PATH           Live markout CSV" \
    "  --microstructure PATH     Live microstructure CSV" \
    "  --output-dir PATH         Dedicated Path-Shape OOS directory" \
    "  --interval-sec N          Poll interval in seconds (default: 5)" \
    "  --once                    Initialize/update/render once" \
    "  -h, --help                Show this help"
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --binary) BINARY="${2:?missing value for --binary}"; shift 2 ;;
    --candidate) CANDIDATE="${2:?missing value for --candidate}"; shift 2 ;;
    --samples) SAMPLES="${2:?missing value for --samples}"; shift 2 ;;
    --markouts) MARKOUTS="${2:?missing value for --markouts}"; shift 2 ;;
    --microstructure) MICROSTRUCTURE="${2:?missing value for --microstructure}"; shift 2 ;;
    --output-dir) OUTPUT_DIR="${2:?missing value for --output-dir}"; shift 2 ;;
    --interval-sec) INTERVAL_SEC="${2:?missing value for --interval-sec}"; shift 2 ;;
    --once) ONCE="1"; shift ;;
    -h|--help) usage; exit 0 ;;
    *) printf 'unknown option: %s\n' "$1" >&2; usage >&2; exit 2 ;;
  esac
done

if [[ ! -x "$BINARY" ]]; then
  printf 'Path-Shape release binary is missing or not executable: %s\n' "$BINARY" >&2
  exit 1
fi
for source in "$CANDIDATE" "$SAMPLES" "$MARKOUTS" "$MICROSTRUCTURE"; do
  if [[ ! -f "$source" ]]; then
    printf 'Path-Shape input is missing: %s\n' "$source" >&2
    exit 1
  fi
done
if [[ ! "$INTERVAL_SEC" =~ ^[1-9][0-9]*$ ]]; then
  printf 'Path-Shape interval must be a positive integer: %s\n' "$INTERVAL_SEC" >&2
  exit 2
fi

IDENTITY_FILE="$OUTPUT_DIR/path_risk_identity_v1.json"
if [[ ! -f "$IDENTITY_FILE" ]]; then
  "$BINARY" ten-minute-path-risk oos init-structural \
    --candidate "$CANDIDATE" \
    --samples "$SAMPLES" \
    --markouts "$MARKOUTS" \
    --microstructure "$MICROSTRUCTURE" \
    --output-dir "$OUTPUT_DIR"
fi

printf '[Path-Shape] 独立未来 OOS 已启动 | RESEARCH ONLY | NO TRADE\n'
launcher_args=(
  --binary "$BINARY"
  --output-dir "$OUTPUT_DIR"
  --interval-sec "$INTERVAL_SEC"
)
if [[ "$ONCE" == "1" ]]; then
  launcher_args+=(--once)
fi
exec bash "$ROOT_DIR/scripts/start_ten_minute_path_risk.sh" "${launcher_args[@]}"
