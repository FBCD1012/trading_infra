#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
source "$ROOT_DIR/scripts/lib/research_supervision.sh"
TEST_DIR="$(mktemp -d)"
trap 'rm -rf "$TEST_DIR"' EXIT

OUTPUT_DIR="$TEST_DIR/oos"
MODELS_DIR="$OUTPUT_DIR/models"
CALLS_PATH="$TEST_DIR/calls.log"
mkdir -p "$MODELS_DIR"
touch "$TEST_DIR/markouts.csv" "$TEST_DIR/microstructure.csv"
for model in m2_z_only.v2 m3_distance_shadow.v2; do
  printf '{}\n' > "$MODELS_DIR/${model}.json"
done

FAKE_BINARY="$TEST_DIR/trading_system"
apply_fake_binary() {
  printf '%s\n' '#!/usr/bin/env bash' 'printf "%s\n" "$*" >> "${M2_TEST_CALLS_PATH:?}"' > "$FAKE_BINARY"
  chmod +x "$FAKE_BINARY"
}
apply_fake_binary

M2_TEST_CALLS_PATH="$CALLS_PATH" \
M2_OOS_BINARY="$FAKE_BINARY" \
M2_OOS_MARKOUTS="$TEST_DIR/markouts.csv" \
M2_OOS_MICROSTRUCTURE="$TEST_DIR/microstructure.csv" \
M2_OOS_MODELS_DIR="$MODELS_DIR" \
M2_OOS_OUTPUT_DIR="$OUTPUT_DIR" \
  bash "$ROOT_DIR/scripts/start_ten_minute_m2_future_oos.sh" --once

grep -q '^ten-minute-m2 oos init .*--candidate m2_z_only.v2 --candidate m3_distance_shadow.v2' "$CALLS_PATH"
grep -q '^ten-minute-m2 oos update --output-dir ' "$CALLS_PATH"
grep -q '^ten-minute-m2 oos status --output-dir ' "$CALLS_PATH"

rm "$MODELS_DIR/m2_z_only.v2.json"
set +e
M2_TEST_CALLS_PATH="$CALLS_PATH" \
M2_OOS_BINARY="$FAKE_BINARY" \
M2_OOS_MARKOUTS="$TEST_DIR/markouts.csv" \
M2_OOS_MICROSTRUCTURE="$TEST_DIR/microstructure.csv" \
M2_OOS_MODELS_DIR="$MODELS_DIR" \
M2_OOS_OUTPUT_DIR="$OUTPUT_DIR" \
  bash "$ROOT_DIR/scripts/start_ten_minute_m2_future_oos.sh" --once >/dev/null 2>&1
status=$?
set -e
[[ "$status" -eq 78 ]]
if research_child_should_restart 78; then
  echo "permanent configuration failure must not be restarted" >&2
  exit 1
fi
research_child_should_restart 1

echo "ten-minute M2 future-OOS launcher test passed"
