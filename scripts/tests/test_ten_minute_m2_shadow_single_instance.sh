#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
TEST_DIR="$(mktemp -d)"
OUTPUT_DIR="$TEST_DIR/output"
SAMPLES="$TEST_DIR/samples.csv"
LOCK_DIR="$TEST_DIR/m2_shadow_runtime_v1.lock"
CALL_LOG="$TEST_DIR/calls.log"
HOLD_BINARY="$TEST_DIR/hold_binary.sh"
QUICK_BINARY="$TEST_DIR/quick_binary.sh"
FIRST_PID=""

cleanup() {
  if [[ -n "$FIRST_PID" ]] && kill -0 "$FIRST_PID" 2>/dev/null; then
    kill "$FIRST_PID" 2>/dev/null || true
    wait "$FIRST_PID" 2>/dev/null || true
  fi
  rm -rf "$TEST_DIR"
}
trap cleanup EXIT

mkdir -p "$OUTPUT_DIR/models"
printf '{}\n' > "$OUTPUT_DIR/m2_future_oos_state_v2.json"
for model_file in m2_z_only.v2.json m2_z_momentum.v2.json m3_distance_shadow.v2.json; do
  printf '{}\n' > "$OUTPUT_DIR/models/$model_file"
done
printf 'event_id\n' > "$SAMPLES"

cat > "$HOLD_BINARY" <<'EOF'
#!/usr/bin/env bash
printf 'hold\n' >> "$FAKE_CALL_LOG"
trap 'exit 0' INT TERM
while true; do
  sleep 1
done
EOF

cat > "$QUICK_BINARY" <<'EOF'
#!/usr/bin/env bash
printf 'quick\n' >> "$FAKE_CALL_LOG"
exit 0
EOF
chmod +x "$HOLD_BINARY" "$QUICK_BINARY"

FAKE_CALL_LOG="$CALL_LOG" \
M2_SHADOW_RUNTIME_LOCK_DIR="$LOCK_DIR" \
TRADING_RESEARCH_BIN_PATH="$HOLD_BINARY" \
M2_SAMPLES_PATH="$SAMPLES" \
M2_OUTPUT_DIR="$OUTPUT_DIR" \
  bash "$ROOT_DIR/scripts/start_ten_minute_m2_shadow.sh" \
    >"$TEST_DIR/first.out" 2>"$TEST_DIR/first.err" &
FIRST_PID=$!

for _ in $(seq 1 50); do
  [[ -f "$CALL_LOG" ]] && grep -q '^hold$' "$CALL_LOG" && break
  sleep 0.1
done
grep -q '^hold$' "$CALL_LOG"

second_status=0
set +e
FAKE_CALL_LOG="$CALL_LOG" \
M2_SHADOW_RUNTIME_LOCK_DIR="$LOCK_DIR" \
TRADING_RESEARCH_BIN_PATH="$QUICK_BINARY" \
M2_SAMPLES_PATH="$SAMPLES" \
M2_OUTPUT_DIR="$OUTPUT_DIR" \
  bash "$ROOT_DIR/scripts/start_ten_minute_m2_shadow.sh" --once \
    >"$TEST_DIR/second.out" 2>"$TEST_DIR/second.err"
second_status=$?
set -e

if [[ "$second_status" != "78" ]]; then
  printf 'expected duplicate launcher status 78, got %s\n' "$second_status" >&2
  exit 1
fi
if grep -q '^quick$' "$CALL_LOG"; then
  printf 'duplicate launcher invoked the model binary\n' >&2
  exit 1
fi

kill "$FIRST_PID"
wait "$FIRST_PID" || true
FIRST_PID=""
for _ in $(seq 1 50); do
  [[ ! -e "$LOCK_DIR" ]] && break
  sleep 0.1
done
[[ ! -e "$LOCK_DIR" ]]

FAKE_CALL_LOG="$CALL_LOG" \
M2_SHADOW_RUNTIME_LOCK_DIR="$LOCK_DIR" \
TRADING_RESEARCH_BIN_PATH="$QUICK_BINARY" \
M2_SAMPLES_PATH="$SAMPLES" \
M2_OUTPUT_DIR="$OUTPUT_DIR" \
  bash "$ROOT_DIR/scripts/start_ten_minute_m2_shadow.sh" --once

[[ "$(grep -c '^quick$' "$CALL_LOG")" == "1" ]]
[[ ! -e "$LOCK_DIR" ]]

printf 'ten-minute M2 shadow single-instance test passed\n'
