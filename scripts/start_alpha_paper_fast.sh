#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."

mkdir -p logs
env_file="logs/binance_fast_env.sh"

echo "[alpha-fast] Binance 网络探测 + 实时 Alpha 纸面胜率测试"
echo "[alpha-fast] 先测速官方 REST/WS 端点，再启动策略"

bash scripts/binance_network_probe.sh --export-file "$env_file"

# shellcheck disable=SC1090
source "$env_file"

exec bash scripts/start_alpha_paper_test.sh "$@"
