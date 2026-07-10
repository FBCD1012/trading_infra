#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."
# Shared terminal effects: scripts/lib/terminal_ui.sh
source scripts/lib/terminal_ui.sh

mkdir -p logs
env_file="logs/binance_fast_env.sh"

ui_logo startup
ui_banner
ui_logo warmup
ui_status wait "探测 Binance REST/WS 最优端点"

bash scripts/binance_network_probe.sh --export-file "$env_file"

# shellcheck disable=SC1090
source "$env_file"

ui_status ready "网络端点已选择，启动实时 Alpha"
ui_logo live

exec bash scripts/start_alpha_paper_test.sh "$@"
