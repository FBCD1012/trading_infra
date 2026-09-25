#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRIPT="$ROOT_DIR/scripts/start_shock_candidate_oos_live.sh"
SOURCE="$ROOT_DIR/crates/trading-research/src/bin/shock_candidate_oos.rs"

grep -q 'shock_candidate_future_oos_v3' "$SCRIPT"
grep -q 'failed_retest_thresholds_v1_20260921_01/thresholds.json' "$SCRIPT"
grep -q 'shock_candidate_future_oos_v6_5a202321f0ad' "$SCRIPT"
grep -q 'shock_candidate_future_oos_v6_history' "$SCRIPT"
grep -q -- '--failed-retest-thresholds' "$SCRIPT"
grep -q -- '--failed-retest-output-dir' "$SCRIPT"
grep -q -- '--failed-retest-history-report' "$SCRIPT"
grep -q 'replay_failed_retest_v6' "$SCRIPT"
grep -q 'dynamic_wall_protocol' "$SOURCE"
grep -q 'EventShock/FailedRetest V6旁路' "$SOURCE"
grep -q 'dynamic_wall_affects_trigger.*false' "$SOURCE"
grep -q 'validate_existing_failed_retest_identity' "$SOURCE"
grep -q '永久配置或身份错误，不再自动重启' "$SCRIPT"

printf 'shock candidate OOS V3 + state-boundary FailedRetest V6 launcher contract: ok\n'
