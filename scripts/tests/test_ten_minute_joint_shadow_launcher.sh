#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRIPT="$ROOT_DIR/scripts/start_ten_minute_joint_shadow.sh"

bash -n "$SCRIPT"
help="$(bash "$SCRIPT" --help)"
grep -q -- '--m2-dir' <<<"$help"
grep -q -- '--path-risk-dir' <<<"$help"
grep -q -- '--output-dir' <<<"$help"

if grep -Eq 'liquidity-serve|polymarket|start_ten_minute_m2|start_path_risk|cargo run' "$SCRIPT"; then
  printf 'joint shadow launcher must not start or build upstream producers\n' >&2
  exit 1
fi

printf 'ten-minute joint shadow launcher isolation: PASS\n'
