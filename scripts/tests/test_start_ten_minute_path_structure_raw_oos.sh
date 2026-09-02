#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRIPT="$ROOT_DIR/scripts/start_ten_minute_path_structure_raw_oos.sh"

[[ -x "$SCRIPT" ]]
help="$($SCRIPT --help)"
grep -q 'Path Structure RAW V2' <<<"$help"
grep -q -- '--liquidity-url' <<<"$help"
if grep -Eq 'path-state|M2|M3|Path Risk|model' <<<"$help"; then
  printf 'raw path launcher exposes model-dependent input\n' >&2
  exit 1
fi
bash -n "$SCRIPT"
