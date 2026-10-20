#!/usr/bin/env bash
set -euo pipefail

runtime_root="${TRADING_RUNTIME_ROOT:-$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)}"
context_root="${ROLLING_CONTEXT_ROOT:-$runtime_root/artifacts/research/available_trade_walkforward_20261006_v1}"
archive_root="${ROLLING_ARCHIVE_ROOT:-$runtime_root/artifacts/market_history/binance_vision_btcusdt}"
output_root="${ROLLING_OUTPUT_ROOT:-$runtime_root/artifacts/research/rolling_entry_10m_walkforward_20261012_v2}"

cd "$runtime_root"

echo "[滚动回测] 历史研究｜入场后固定10分钟｜20分钟状态＋多尺度成交＋6根闭合K线"
echo "[边界] 按日期前滚｜10分钟隔离｜不接实盘｜不自动替换模型"

cargo run --release --offline -p trading-research --bin rolling_entry_research -- \
  --context-root "$context_root" \
  --archive-root "$archive_root" \
  --output "$output_root" \
  "$@"

node "$runtime_root/scripts/audit_rolling_entry_artifact.mjs" "$output_root"
