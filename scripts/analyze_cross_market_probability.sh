#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

CONFIG_PATH="${CONFIG_PATH:-config.yaml}"
REPORT_PATH=""

while [[ $# -gt 0 ]]; do
  case "$1" in
    --config)
      CONFIG_PATH="${2:?missing value for --config}"
      shift 2
      ;;
    --path)
      REPORT_PATH="${2:?missing value for --path}"
      shift 2
      ;;
    -h|--help)
      echo "Usage: scripts/analyze_cross_market_probability.sh [--config PATH] [--path CSV]"
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      exit 2
      ;;
  esac
done

command=(cargo run --quiet --release --features research-cli --bin trading_research -- cross-market-probability-report --config "$CONFIG_PATH")
if [[ -n "$REPORT_PATH" ]]; then
  command+=(--path "$REPORT_PATH")
fi
exec "${command[@]}"
