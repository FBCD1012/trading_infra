#!/usr/bin/env bash
set -euo pipefail
ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
RUNTIME_ROOT="${TRADING_RUNTIME_ROOT:-/Users/dongqing/trading_system}"
export TRADING_RUNTIME_ROOT="$RUNTIME_ROOT"
if [[ -n "${FIXED_JOINT_WALL_CANDIDATE:-}" ]]; then
  printf '[失败] 成交动态模型不能混入旧墙候选\n' >&2
  exit 78
fi
export FIXED_JOINT_ARTIFACT="${FIXED_JOINT_ARTIFACT:-$RUNTIME_ROOT/artifacts/research/available_trade_live_20261006_v1/model.json}"
export FIXED_JOINT_OUTPUT_DIR="${FIXED_JOINT_OUTPUT_DIR:-$RUNTIME_ROOT/logs/available_trade_future_oos_v1}"
export FIXED_JOINT_UPSTREAM_LOG="${FIXED_JOINT_UPSTREAM_LOG:-$RUNTIME_ROOT/logs/available_trade_upstream.log}"
exec bash "$ROOT_DIR/scripts/start_fixed_joint_probability_live.sh" "$@"
