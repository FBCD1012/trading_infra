#!/usr/bin/env bash
set -euo pipefail
ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
RUNTIME_ROOT="${TRADING_RUNTIME_ROOT:-/Users/dongqing/trading_system}"
export TRADING_RUNTIME_ROOT="$RUNTIME_ROOT"
export FIXED_JOINT_WALL_CANDIDATE="${FIXED_JOINT_WALL_CANDIDATE:-$RUNTIME_ROOT/artifacts/research/joint_active_wall_frozen_20261003_v1/model.json}"
export FIXED_JOINT_OUTPUT_DIR="${FIXED_JOINT_OUTPUT_DIR:-$RUNTIME_ROOT/logs/active_wall_joint_future_oos_v8}"
exec bash "$ROOT_DIR/scripts/start_fixed_joint_probability_live.sh" "$@"
