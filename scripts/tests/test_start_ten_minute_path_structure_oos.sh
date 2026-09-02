#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRIPT="$ROOT_DIR/scripts/start_ten_minute_path_structure_oos.sh"
help="$($SCRIPT --help)"
grep -q 'never starts or stops Liquidity' <<<"$help"
if grep -Eq 'liquidity-serve|start_path_risk|start_ten_minute_pricing' "$SCRIPT"; then
  printf 'launcher must not own upstream services\n' >&2
  exit 1
fi
bash -n "$SCRIPT"
