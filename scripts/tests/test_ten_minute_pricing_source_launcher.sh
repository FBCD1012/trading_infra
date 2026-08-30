#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRIPT="$ROOT_DIR/scripts/start_ten_minute_pricing_source.sh"

bash -n "$SCRIPT"
help="$(bash "$SCRIPT" --help)"
grep -q -- '--liquidity-url' <<<"$help"
grep -q -- '--database' <<<"$help"
grep -q -- '--stale-after-ms' <<<"$help"
grep -q 'ten-minute-pricing-source' "$SCRIPT"

if grep -Eq 'liquidity-serve|polymarket|crowd-entry|formal.trade|cargo (run|build)' "$SCRIPT"; then
  printf 'pricing source launcher must only attach to existing Liquidity facts\n' >&2
  exit 1
fi

printf 'ten-minute pricing source launcher isolation: PASS\n'
