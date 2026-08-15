#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
TEST_DIR="$(mktemp -d)"
OUTPUT_DIR="$TEST_DIR/path-shape-runtime"
CANDIDATE="$TEST_DIR/path-shape.json"
SAMPLES="$TEST_DIR/samples.csv"
MARKOUTS="$TEST_DIR/markouts.csv"
MICROSTRUCTURE="$TEST_DIR/microstructure.csv"
FAKE_BINARY="$TEST_DIR/fake_binary.sh"
CALL_LOG="$TEST_DIR/calls.log"

cleanup() {
  rm -rf "$TEST_DIR"
}
trap cleanup EXIT

for source in "$CANDIDATE" "$SAMPLES" "$MARKOUTS" "$MICROSTRUCTURE"; do
  printf '{}\n' > "$source"
done

printf '%s\n' \
  '#!/usr/bin/env bash' \
  'set -euo pipefail' \
  'printf "%s\n" "$*" >> "$FAKE_CALL_LOG"' \
  'if [[ "$*" == *"oos init-structural"* ]]; then' \
  '  while [[ $# -gt 0 ]]; do' \
  '    if [[ "$1" == "--output-dir" ]]; then output_dir="$2"; break; fi' \
  '    shift' \
  '  done' \
  '  mkdir -p "$output_dir"' \
  '  printf "{}\n" > "$output_dir/path_risk_identity_v1.json"' \
  '  printf "{\"events\": []}\n" > "$output_dir/path_risk_runtime_state_v1.json"' \
  'fi' > "$FAKE_BINARY"
chmod +x "$FAKE_BINARY"

run_shape() {
  FAKE_CALL_LOG="$CALL_LOG" bash "$ROOT_DIR/scripts/start_path_shape_oos.sh" \
    --binary "$FAKE_BINARY" \
    --candidate "$CANDIDATE" \
    --samples "$SAMPLES" \
    --markouts "$MARKOUTS" \
    --microstructure "$MICROSTRUCTURE" \
    --output-dir "$OUTPUT_DIR" \
    --once
}

first_output="$(run_shape)"
[[ "$first_output" == *"[Path-Shape] 独立未来 OOS 已启动"* ]]
grep -q '^ten-minute-path-risk oos init-structural ' "$CALL_LOG"
grep -q '^ten-minute-path-risk oos update ' "$CALL_LOG"
[[ "$(grep -c '^ten-minute-path-risk oos init-structural ' "$CALL_LOG")" == "1" ]]

second_output="$(run_shape)"
[[ "$second_output" == *"[Path-Shape] 独立未来 OOS 已启动"* ]]
[[ "$(grep -c '^ten-minute-path-risk oos init-structural ' "$CALL_LOG")" == "1" ]]
[[ "$(grep -c '^ten-minute-path-risk oos update ' "$CALL_LOG")" == "2" ]]

source_text="$(<"$ROOT_DIR/scripts/start_path_shape_oos.sh")"
for forbidden in ten-minute-m2 M2-Z M3 start_all_strategy start_ten_minute_pricing_display; do
  [[ "$source_text" != *"$forbidden"* ]]
done

printf 'standalone Path-Shape OOS launcher test passed\n'
