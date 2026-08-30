#!/usr/bin/env bash
set -euo pipefail

# Explicit entry point for raw-only inference and the isolated V2 OOS ledger.
ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
exec bash "$ROOT_DIR/scripts/start_path_risk_v2_live_oos.sh" "$@"
