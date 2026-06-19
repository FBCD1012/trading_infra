#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."

mkdir -p logs

export NO_DISPLAY_LOG="${NO_DISPLAY_LOG:-1}"
export DISABLE_DECISION_LOG="${DISABLE_DECISION_LOG:-1}"
export DISABLE_LIQUIDITY_READINESS_LOG="${DISABLE_LIQUIDITY_READINESS_LOG:-1}"
export DISABLE_ALPHA_SHADOW_LOG="${DISABLE_ALPHA_SHADOW_LOG:-1}"
export ALPHA_PAPER_COMPACT_CSV="${ALPHA_PAPER_COMPACT_CSV:-1}"

echo "[alpha-paper] 实时 Alpha 纸面胜率测试启动"
echo "[alpha-paper] 10m结算CSV：logs/alpha_paper_settlements.csv"
echo "[alpha-paper] 盘口health缓存：logs/current_liquidity_health.json"
echo "[alpha-paper] 盘口snapshot缓存：logs/current_liquidity_snapshot.json"
echo "[alpha-paper] 低落盘：只保留结算CSV；实时JSONL/shadow/终端tee日志默认关闭"
echo "[alpha-paper] 停止方式：Ctrl-C"

exec bash scripts/start_strategy_display.sh "$@"
