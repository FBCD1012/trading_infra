#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

mkdir -p "$TMP_DIR/source" "$TMP_DIR/model"
touch "$TMP_DIR/source/m2_live_shadow_state_v1.json"
touch "$TMP_DIR/model/m4_dual_head_blended_model_v3.json"

FAKE_BINARY="$TMP_DIR/trading_system"
CALLS="$TMP_DIR/calls"
cat >"$FAKE_BINARY" <<'EOF'
#!/usr/bin/env bash
printf '%s\n' "$*" >>"${M4_TEST_CALLS:?}"
if [[ "$*" == *" oos init "* ]]; then
  output=""
  while [[ $# -gt 0 ]]; do
    if [[ "$1" == "--output-dir" ]]; then output="$2"; break; fi
    shift
  done
  mkdir -p "$output"
  touch "$output/m4_future_oos_state_v1.json"
fi
EOF
chmod +x "$FAKE_BINARY"

M4_TEST_CALLS="$CALLS" bash "$ROOT_DIR/scripts/start_ten_minute_m4_future_oos.sh" \
  --binary "$FAKE_BINARY" \
  --source-dir "$TMP_DIR/source" \
  --model "$TMP_DIR/model/m4_dual_head_blended_model_v3.json" \
  --output-dir "$TMP_DIR/output" \
  --once

grep -F "ten-minute-m4 oos init" "$CALLS"
grep -F "ten-minute-m4 oos update" "$CALLS"
grep -F "ten-minute-m4 oos status" "$CALLS"
