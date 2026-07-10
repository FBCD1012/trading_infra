#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."
# Shared terminal effects: scripts/lib/terminal_ui.sh
source scripts/lib/terminal_ui.sh

mkdir -p logs

export NO_DISPLAY_LOG="${NO_DISPLAY_LOG:-1}"
export DISABLE_DECISION_LOG="${DISABLE_DECISION_LOG:-1}"
export DISABLE_LIQUIDITY_READINESS_LOG="${DISABLE_LIQUIDITY_READINESS_LOG:-1}"
export DISABLE_ALPHA_SHADOW_LOG="${DISABLE_ALPHA_SHADOW_LOG:-1}"
export ALPHA_PAPER_COMPACT_CSV="${ALPHA_PAPER_COMPACT_CSV:-1}"

ui_logo paper
ui_status info "模式=实时Alpha | 周期=10m | 账户=纸面观察"
ui_status info "落盘=结算CSV | 详细日志=关闭 | Ctrl-C停止"

exec bash scripts/start_strategy_display.sh "$@"
