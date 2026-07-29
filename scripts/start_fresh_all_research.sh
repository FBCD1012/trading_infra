#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

CONFIG_PATH="${CONFIG_PATH:-config.yaml}"
BIND_ADDR="${BIND_ADDR:-127.0.0.1:8787}"
ARCHIVE_ROOT="${ARCHIVE_ROOT:-artifacts/runtime_resets/fresh_research}"
RUN_ID=""
PLAN_ONLY=0
ARCHIVE_ONLY=0

usage() {
  printf '%s\n' \
    "Usage: bash scripts/start_fresh_all_research.sh [options]" \
    "" \
    "Archive the current formal research generation, verify it, then start" \
    "the ten-minute model and every other research pipeline." \
    "" \
    "Options:" \
    "  --config PATH       Config file (default: config.yaml)" \
    "  --bind ADDRESS      Service bind address (default: 127.0.0.1:8787)" \
    "  --archive-root DIR  Archive destination root" \
    "  --run-id ID         Explicit archive generation identifier" \
    "  --plan-only         Preview exact files; do not archive or start" \
    "  --archive-only      Archive and verify; do not start" \
    "  -h, --help          Show this help"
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
    --archive-root)
      [[ $# -ge 2 ]] || { echo "--archive-root requires a directory" >&2; exit 2; }
      ARCHIVE_ROOT="$2"
      shift 2
      ;;
    --run-id)
      [[ $# -ge 2 ]] || { echo "--run-id requires an identifier" >&2; exit 2; }
      RUN_ID="$2"
      shift 2
      ;;
    --plan-only)
      PLAN_ONLY=1
      shift
      ;;
    --archive-only)
      ARCHIVE_ONLY=1
      shift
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

if [[ "$PLAN_ONLY" == "1" && "$ARCHIVE_ONLY" == "1" ]]; then
  echo "--plan-only and --archive-only cannot be combined" >&2
  exit 2
fi

ARCHIVE_ARGS=(
  --root "$ROOT_DIR"
  --config "$CONFIG_PATH"
  --archive-root "$ARCHIVE_ROOT"
)
if [[ -n "$RUN_ID" ]]; then
  ARCHIVE_ARGS+=(--run-id "$RUN_ID")
fi
if [[ "$PLAN_ONLY" == "1" ]]; then
  ARCHIVE_ARGS+=(--plan-only)
fi

python3 scripts/archive_fresh_research.py "${ARCHIVE_ARGS[@]}"

if [[ "$PLAN_ONLY" == "1" ]]; then
  exit 0
fi
if [[ "$ARCHIVE_ONLY" == "1" ]]; then
  exit 0
fi

CONFIG_PATH="$CONFIG_PATH" BIND_ADDR="$BIND_ADDR" \
  exec bash scripts/start_all_strategy_research.sh
