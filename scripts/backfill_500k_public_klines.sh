#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."

SYMBOL="${SYMBOL:-BTCUSDT}"
LIMIT_1M="${LIMIT_1M:-500000}"
LIMIT_5M="${LIMIT_5M:-100200}"

echo "[backfill] Binance public data -> local backtest cache"
echo "[backfill] symbol=${SYMBOL} 1m=${LIMIT_1M} 5m=${LIMIT_5M}"
echo "[backfill] source=https://data.binance.vision"

python3 scripts/backfill_binance_public_klines.py \
  --symbol "${SYMBOL}" \
  --limit-1m "${LIMIT_1M}" \
  --limit-5m "${LIMIT_5M}"

echo "[backfill] done"
