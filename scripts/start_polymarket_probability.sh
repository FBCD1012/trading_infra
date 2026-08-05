#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"
source scripts/lib/terminal_ui.sh
export BTC_ALPHA_ROOT="$ROOT_DIR"

CONFIG_PATH="${CONFIG_PATH:-config.yaml}"
OUTPUT_PATH="${POLYMARKET_OUTPUT_PATH:-}"
RELEASE="${RELEASE:-0}"
ASSET_IDS=()

usage() {
  cat <<'USAGE'
Usage:
  scripts/start_polymarket_probability.sh [options]

Options:
  --config PATH       Config file. Default: config.yaml
  --asset-id ID       Polymarket outcome token ID; repeat for multiple outcomes
  --output PATH       Override the configured CSV output path
  --release           Run the release binary
  -h, --help          Show this help

Environment:
  POLYMARKET_ASSET_IDS=id1,id2    Comma-separated token IDs
  POLYMARKET_OUTPUT_PATH=PATH     CSV output override

With no command-line or environment token IDs, polymarket.assets from the
configuration file is used. This collector uses the public Market Channel and
does not require an API key.
USAGE
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --config)
      CONFIG_PATH="${2:?missing value for --config}"
      shift 2
      ;;
    --asset-id)
      ASSET_IDS+=("${2:?missing value for --asset-id}")
      shift 2
      ;;
    --output)
      OUTPUT_PATH="${2:?missing value for --output}"
      shift 2
      ;;
    --release)
      RELEASE="1"
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      usage >&2
      exit 2
      ;;
  esac
done

if [[ ! -f "$CONFIG_PATH" ]]; then
  echo "[错误] 配置文件不存在：$CONFIG_PATH" >&2
  exit 1
fi

if [[ ${#ASSET_IDS[@]} -eq 0 && -n "${POLYMARKET_ASSET_IDS:-}" ]]; then
  IFS=',' read -r -a ASSET_IDS <<<"$POLYMARKET_ASSET_IDS"
fi

BIN_PATH="${TRADING_SYSTEM_BIN_PATH:-}"
if [[ -z "$BIN_PATH" ]]; then
  if [[ "$RELEASE" == "1" ]]; then
    cargo build --release --quiet
    BIN_PATH="target/release/trading_system"
  else
    cargo build --quiet
    BIN_PATH="target/debug/trading_system"
  fi
fi
command=("$BIN_PATH" polymarket-probability --config "$CONFIG_PATH")
if ((${#ASSET_IDS[@]} > 0)); then
  for asset_id in "${ASSET_IDS[@]}"; do
    if [[ -n "$asset_id" ]]; then
      command+=(--asset-id "$asset_id")
    fi
  done
fi
if [[ -n "$OUTPUT_PATH" ]]; then
  command+=(--output "$OUTPUT_PATH")
fi

asset_source="config"
if [[ ${#ASSET_IDS[@]} -gt 0 ]]; then
  asset_source="override:${#ASSET_IDS[@]}"
fi
if [[ "${BTC_ALPHA_PARENT_SESSION:-0}" != "1" ]]; then
  ui_session_header "POLYMARKET SESSION" "BTC probability research | read-only"
  ui_panel "POLYMARKET" live "Public market channel | token ${asset_source}" \
    "Config  $(ui_repo_path "$CONFIG_PATH")" \
    "No API key | Binance Alpha unchanged"
fi
exec env RUST_LOG="${RUST_LOG:-warn}" "${command[@]}"
