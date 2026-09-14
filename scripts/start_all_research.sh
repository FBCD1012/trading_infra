#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"
source scripts/lib/binance_rest_gateway.sh

CONFIG_PATH="${CONFIG_PATH:-config.yaml}"
BIND_ADDR="${BIND_ADDR:-127.0.0.1:8787}"

usage() {
  printf '%s\n' \
    "Usage: bash scripts/start_all_research.sh [options]" \
    "" \
    "Start the ten-minute model and every other research pipeline." \
    "" \
    "Options:" \
    "  --config PATH   Config file (default: config.yaml)" \
    "  --bind ADDRESS  Service bind address (default: 127.0.0.1:8787)" \
    "  -h, --help      Show this help"
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --config)
      [[ $# -ge 2 ]] || { echo "--config requires a path" >&2; exit 2; }
      CONFIG_PATH="$2"
      shift 2
      ;;
    --bind)
      [[ $# -ge 2 ]] || { echo "--bind requires an address" >&2; exit 2; }
      BIND_ADDR="$2"
      shift 2
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "unknown option: $1" >&2
      usage >&2
      exit 2
      ;;
  esac
done

CONFIG_PATH="$CONFIG_PATH" BIND_ADDR="$BIND_ADDR" \
  exec bash scripts/start_all_strategy_research.sh
