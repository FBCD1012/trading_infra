#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRIPT="$ROOT_DIR/scripts/start_ten_minute_path_structure_live.sh"

[[ -x "$SCRIPT" ]] || {
  printf 'one-click Path Structure launcher is missing or not executable\n' >&2
  exit 1
}

help="$($SCRIPT --help)"
grep -q 'Liquidity + Wall V2 + Path Structure RAW V2' <<<"$help"
grep -q 'Ctrl-C stops every owned process' <<<"$help"

grep -q 'liquidity-serve' "$SCRIPT"
grep -q 'start_ten_minute_path_structure_raw_oos.sh' "$SCRIPT"
grep -q 'process_tree.sh' "$SCRIPT"
grep -q '"latest_execution_grade":true' "$SCRIPT"
grep -q '"high_confidence_ready":true' "$SCRIPT"
grep -q '"latest_orderbook_status":"Ready"' "$SCRIPT"
grep -q 'TRADING_SESSION_ID' "$SCRIPT"
grep -q 'TRADING_OBSERVABILITY_TERMINAL=0' "$SCRIPT"

if grep -Eq 'trace follow|TRACE_FOLLOW_PID' "$SCRIPT"; then
  printf 'one-click raw Path Structure launcher must persist traces silently without a CLI follower\n' >&2
  exit 1
fi

if grep -Eq 'start_path_risk|path-state|M2|M3|start_ten_minute_pricing|joint_probability|alpha|strategy' "$SCRIPT"; then
  printf 'one-click raw Path Structure launcher must not start Path Risk, M2/M3, pricing, joint probability, Alpha, or strategies\n' >&2
  exit 1
fi

bash -n "$SCRIPT"
