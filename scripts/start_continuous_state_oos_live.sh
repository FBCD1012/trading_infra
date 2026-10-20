#!/usr/bin/env bash
set -euo pipefail
ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
export TRADING_RUNTIME_ROOT="${TRADING_RUNTIME_ROOT:-$ROOT_DIR}"
exec python3 "$ROOT_DIR/scripts/lib/continuous_state_launcher.py" "$@"
