#!/usr/bin/env bash
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
script="$root/scripts/start_btc_options_research.sh"

grep -q 'scripts/lib/binance_rest_gateway.sh' "$script"
grep -q 'binance_rest_gateway_ensure' "$script"
grep -q 'BINANCE_REST_CALLER_ID' "$script"

set +e
output="$(TELEGRAM_BOT_TOKEN=test-only-token TELEGRAM_CHAT_ID= bash "$script" --source deribit --binary /definitely/missing 2>&1)"
status=$?
set -e
[[ $status -eq 2 ]]
[[ "$output" == *"同时设置 TELEGRAM_BOT_TOKEN 和 TELEGRAM_CHAT_ID"* ]]
[[ "$output" != *"test-only-token"* ]]

set +e
output="$(TELEGRAM_BOT_TOKEN= TELEGRAM_CHAT_ID=test-only-chat bash "$script" --source deribit --binary /definitely/missing 2>&1)"
status=$?
set -e
[[ $status -eq 2 ]]
[[ "$output" == *"同时设置 TELEGRAM_BOT_TOKEN 和 TELEGRAM_CHAT_ID"* ]]
[[ "$output" != *"test-only-chat"* ]]

echo "ok: Telegram launcher validates paired credentials without secret disclosure"
