#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."
python3 scripts/backfill_microstructure_90d.py --days 90 "$@"
