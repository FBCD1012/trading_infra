#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
LAUNCHER="$ROOT_DIR/scripts/start_ten_minute_m4_shadow.sh"
TEST_DIR="$(mktemp -d)"
MODEL="$TEST_DIR/m4.json"
PHASE_DIR="$TEST_DIR/phase"
PRICING="$TEST_DIR/pricing.csv"
MICRO="$TEST_DIR/micro.csv"
OUTPUT_DIR="$TEST_DIR/output"
CALLS="$TEST_DIR/calls.log"
FAKE_BINARY="$TEST_DIR/fake_binary.sh"
HOLD_BINARY="$TEST_DIR/hold_binary.sh"
FIRST_PID=""

cleanup() {
  if [[ -n "$FIRST_PID" ]] && kill -0 "$FIRST_PID" 2>/dev/null; then
    kill "$FIRST_PID" 2>/dev/null || true
    wait "$FIRST_PID" 2>/dev/null || true
  fi
  rm -rf "$TEST_DIR"
}
trap cleanup EXIT

mkdir -p "$PHASE_DIR"
printf '{}\n' > "$MODEL"
for phase in m2_z_only.v2 m2_z_momentum.v2 m3_distance_shadow.v2; do
  printf '{}\n' > "$PHASE_DIR/$phase.json"
done
printf 'header\n' > "$PRICING"
printf 'header\n' > "$MICRO"

cat > "$FAKE_BINARY" <<'EOF'
#!/usr/bin/env bash
printf '%s\n' "$*" >> "$FAKE_CALLS"
if [[ "$*" == *" shadow init "* ]]; then
  mkdir -p "$FAKE_OUTPUT"
  printf '{}\n' > "$FAKE_OUTPUT/m4_post_pair_shadow_identity_v1.json"
fi
exit 0
EOF
chmod +x "$FAKE_BINARY"

help_text="$(bash "$LAUNCHER" --help)"
for required in --model --phase-models-dir --pricing-samples --microstructure --output-dir --interval-sec --once; do
  [[ "$help_text" == *"$required"* ]]
done

FAKE_CALLS="$CALLS" FAKE_OUTPUT="$OUTPUT_DIR" \
  bash "$LAUNCHER" \
    --binary "$FAKE_BINARY" \
    --model "$MODEL" \
    --phase-models-dir "$PHASE_DIR" \
    --pricing-samples "$PRICING" \
    --microstructure "$MICRO" \
    --output-dir "$OUTPUT_DIR" \
    --interval-sec 1 \
    --once

[[ "$(wc -l < "$CALLS" | tr -d ' ')" == "3" ]]
first_call="$(sed -n '1p' "$CALLS")"
second_call="$(sed -n '2p' "$CALLS")"
third_call="$(sed -n '3p' "$CALLS")"
[[ "$first_call" == *"ten-minute-m4 shadow init"* ]]
[[ "$first_call" == *"--model $MODEL"* ]]
[[ "$first_call" == *"--phase-models-dir $PHASE_DIR"* ]]
[[ "$first_call" == *"--pricing-samples $PRICING"* ]]
[[ "$first_call" == *"--microstructure $MICRO"* ]]
[[ "$second_call" == *"ten-minute-m4 shadow update --output-dir $OUTPUT_DIR"* ]]
[[ "$third_call" == *"ten-minute-m4 shadow status --output-dir $OUTPUT_DIR"* ]]

: > "$CALLS"
mkdir -p "$OUTPUT_DIR/m4_post_pair_shadow_runtime_v1.lock"
printf '99999999\n' > "$OUTPUT_DIR/m4_post_pair_shadow_runtime_v1.lock/pid"
FAKE_CALLS="$CALLS" FAKE_OUTPUT="$OUTPUT_DIR" \
  bash "$LAUNCHER" --binary "$FAKE_BINARY" --model "$MODEL" \
    --phase-models-dir "$PHASE_DIR" --pricing-samples "$PRICING" \
    --microstructure "$MICRO" --output-dir "$OUTPUT_DIR" --once
[[ "$(wc -l < "$CALLS" | tr -d ' ')" == "2" ]]
[[ ! -e "$OUTPUT_DIR/m4_post_pair_shadow_runtime_v1.lock" ]]

cat > "$HOLD_BINARY" <<'EOF'
#!/usr/bin/env bash
printf '%s\n' "$*" >> "$FAKE_CALLS"
trap 'exit 0' INT TERM
if [[ "$*" == *" shadow update "* ]]; then
  while true; do sleep 1; done
fi
exit 0
EOF
chmod +x "$HOLD_BINARY"
: > "$CALLS"
FAKE_CALLS="$CALLS" \
  bash "$LAUNCHER" --binary "$HOLD_BINARY" --model "$MODEL" \
    --phase-models-dir "$PHASE_DIR" --pricing-samples "$PRICING" \
    --microstructure "$MICRO" --output-dir "$OUTPUT_DIR" --interval-sec 1 \
    >"$TEST_DIR/first.out" 2>"$TEST_DIR/first.err" &
FIRST_PID=$!
for _ in $(seq 1 50); do
  grep -q 'shadow update' "$CALLS" 2>/dev/null && break
  sleep 0.1
done
grep -q 'shadow update' "$CALLS"

set +e
FAKE_CALLS="$CALLS" FAKE_OUTPUT="$OUTPUT_DIR" \
  bash "$LAUNCHER" --binary "$FAKE_BINARY" --model "$MODEL" \
    --phase-models-dir "$PHASE_DIR" --pricing-samples "$PRICING" \
    --microstructure "$MICRO" --output-dir "$OUTPUT_DIR" --once \
    >"$TEST_DIR/second.out" 2>"$TEST_DIR/second.err"
second_status=$?
set -e
[[ "$second_status" == "78" ]]

kill "$FIRST_PID"
wait "$FIRST_PID" || true
FIRST_PID=""
for _ in $(seq 1 50); do
  [[ ! -e "$OUTPUT_DIR/m4_post_pair_shadow_runtime_v1.lock" ]] && break
  sleep 0.1
done
[[ ! -e "$OUTPUT_DIR/m4_post_pair_shadow_runtime_v1.lock" ]]

printf 'ten-minute M4 post-pair shadow launcher test passed\n'
