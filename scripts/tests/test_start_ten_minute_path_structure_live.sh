#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRIPT="$ROOT_DIR/scripts/start_ten_minute_path_structure_live.sh"

[[ -x "$SCRIPT" ]] || {
  printf 'one-click Path Structure launcher is missing or not executable\n' >&2
  exit 1
}

help="$($SCRIPT --help)"
grep -q 'Liquidity + Path Risk V2 RAW + Path Structure V1' <<<"$help"
grep -q 'Ctrl-C stops every owned process' <<<"$help"

grep -q 'start_path_risk_v2_raw_oos.sh' "$SCRIPT"
grep -q 'start_ten_minute_path_structure_oos.sh' "$SCRIPT"
grep -q 'process_tree.sh' "$SCRIPT"
grep -q '"latest_execution_grade":true' "$SCRIPT"
grep -q '"high_confidence_ready":true' "$SCRIPT"
grep -q '"latest_orderbook_status":"Ready"' "$SCRIPT"

if grep -Eq 'start_ten_minute_pricing|joint_probability|alpha|strategy' "$SCRIPT"; then
  printf 'one-click Path Structure launcher must not start pricing, joint probability, Alpha, or strategies\n' >&2
  exit 1
fi

bash -n "$SCRIPT"
