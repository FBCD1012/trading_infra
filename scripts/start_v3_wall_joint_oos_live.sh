#!/usr/bin/env bash
set -euo pipefail
ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
RUNTIME_ROOT="${TRADING_RUNTIME_ROOT:-/Users/dongqing/trading_system}"
export TRADING_RUNTIME_ROOT="$RUNTIME_ROOT"
if [[ -n "${FIXED_JOINT_WALL_CANDIDATE:-}" ]]; then
  # Explicit legacy override remains available; never mix its ledger with the new model.
  export FIXED_JOINT_OUTPUT_DIR="${FIXED_JOINT_OUTPUT_DIR:-$RUNTIME_ROOT/logs/v3_wall_joint_future_oos_v1}"
else
  export FIXED_JOINT_ARTIFACT="${FIXED_JOINT_ARTIFACT:-$RUNTIME_ROOT/artifacts/research/v3_full_dynamic_live_20261005_v1/model.json}"
  # Clock-evidence preservation changes the OOS build identity. Keep v1/v2 ledgers intact.
  export FIXED_JOINT_OUTPUT_DIR="${FIXED_JOINT_OUTPUT_DIR:-$RUNTIME_ROOT/logs/v3_full_dynamic_future_oos_v3}"
fi
exec bash "$ROOT_DIR/scripts/start_fixed_joint_probability_live.sh" "$@"
