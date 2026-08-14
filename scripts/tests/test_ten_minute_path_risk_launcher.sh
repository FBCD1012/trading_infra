#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
TEST_DIR="$(mktemp -d)"
OUTPUT_DIR="$TEST_DIR/runtime"
FAKE_BINARY="$TEST_DIR/fake_binary.sh"
CALL_LOG="$TEST_DIR/calls.log"

cleanup() {
  rm -rf "$TEST_DIR"
}
trap cleanup EXIT

mkdir -p "$OUTPUT_DIR"
printf '{}\n' > "$OUTPUT_DIR/path_risk_identity_v1.json"
printf '%s\n' \
  '{' \
  '  "updated_at_ms": 2000000180100,' \
  '  "events": [{' \
  '    "window_id": "window-1",' \
  '    "window_start_ms": 2000000000000,' \
  '    "target_settlement_ms": 2000000600000,' \
  '    "phases": {' \
  '      "seconds120": {' \
  '        "lifecycle": "predicted",' \
  '        "scheduled_observation_ms": 2000000120000,' \
  '        "prediction": {' \
  '          "predicted_at_ms": 2000000120100,' \
  '          "distribution": {' \
  '            "upper_excursion": {"p50": 4, "p80": 8, "p95": 12},' \
  '            "lower_excursion": {"p50": 3, "p80": 7, "p95": 11},' \
  '            "upper_time": {"p50": 80000, "p80": 160000, "p95": 240000},' \
  '            "lower_time": {"p50": 90000, "p80": 170000, "p95": 250000},' \
  '            "first_upper_probability": 0.4,' \
  '            "first_lower_probability": 0.35,' \
  '            "neither_probability": 0.25,' \
  '            "material_move_bps": 4.0' \
  '          }' \
  '        },' \
  '        "settlement": null' \
  '      }' \
  '    }' \
  '  }]' \
  '}' > "$OUTPUT_DIR/path_risk_runtime_state_v1.json"

printf '%s\n' \
  '#!/usr/bin/env bash' \
  'printf "%s\n" "$*" >> "$FAKE_CALL_LOG"' \
  'exit 0' > "$FAKE_BINARY"
chmod +x "$FAKE_BINARY"

first_output="$(FAKE_CALL_LOG="$CALL_LOG" PATH_RISK_BINARY_PATH="$FAKE_BINARY" \
  PATH_RISK_OUTPUT_DIR="$OUTPUT_DIR" \
  bash "$ROOT_DIR/scripts/start_ten_minute_path_risk.sh" --once)"
[[ "$first_output" == *"[窗口开始]"* ]]
[[ "$first_output" == *"[路径预测 120秒]"* ]]
[[ "$first_output" != *"P(UP)"* ]]
[[ "$first_output" != *"P(DOWN)"* ]]
grep -q '^ten-minute-path-risk oos update --output-dir ' "$CALL_LOG"

second_output="$(FAKE_CALL_LOG="$CALL_LOG" PATH_RISK_BINARY_PATH="$FAKE_BINARY" \
  PATH_RISK_OUTPUT_DIR="$OUTPUT_DIR" \
  bash "$ROOT_DIR/scripts/start_ten_minute_path_risk.sh" --once)"
[[ "$second_output" != *"[窗口开始]"* ]]
[[ "$second_output" != *"[路径预测 120秒]"* ]]
[[ "$(grep -c '^\[窗口开始\]' "$OUTPUT_DIR/path_risk_console_v1.log")" == "1" ]]
[[ "$(grep -c '^\[路径预测 120秒\]' "$OUTPUT_DIR/path_risk_console_v1.log")" == "1" ]]

printf 'ten-minute PathRisk standalone launcher test passed\n'
