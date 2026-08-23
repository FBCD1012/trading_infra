#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

mkdir -p "$TMP_DIR/source" "$TMP_DIR/model"
printf '{"updated_at_ms":1160000,"events":[]}\n' >"$TMP_DIR/source/m2_live_shadow_state_v1.json"
touch "$TMP_DIR/model/m4_dual_head_blended_model_v3.json"

FAKE_BINARY="$TMP_DIR/trading_system"
CALLS="$TMP_DIR/calls"
cat >"$FAKE_BINARY" <<'EOF'
#!/usr/bin/env bash
printf '%s\n' "$*" >>"${M4_TEST_CALLS:?}"
printf 'M4 固定十分钟 Future OOS · RESEARCH ONLY · NO TRADE\n'
printf '整体 · Brier=0.230873 · LogLoss=0.653248 · AUC=0.500000 · ECE=0.469013\n'
if [[ "$*" == *" oos init "* ]]; then
  output=""
  while [[ $# -gt 0 ]]; do
    if [[ "$1" == "--output-dir" ]]; then output="$2"; break; fi
    shift
  done
  if [[ -d "$output" ]] && find "$output" -mindepth 1 -print -quit | grep -q .; then
    printf 'launcher polluted M4 output before initialization\n' >&2
    exit 79
  fi
  mkdir -p "$output"
  printf '{"events":[]}\n' >"$output/m4_future_oos_state_v1.json"
fi
EOF
chmod +x "$FAKE_BINARY"

FAKE_RENDERER="$TMP_DIR/renderer.py"
cat >"$FAKE_RENDERER" <<'EOF'
#!/usr/bin/env python3
import sys

mode = sys.argv[sys.argv.index("--mode") + 1]
if mode == "events":
    print("window:old-event:400000\t[窗口开始] 08:06:40→08:16:40 | M2出数=08:08:40 | M3出数=08:09:40")
    print("settlement:old-event:1000164\t[结果结算] 实际=UP | M2头=HIT | M3头=HIT | lag=164ms")
    print("window:live-event:1000000\t[窗口开始] 08:16:40→08:26:40 | M2出数=08:18:40 | M3出数=08:19:40")
    print("prediction-start:live-event:1120500\t[M4预测] M2头=UP 55.8% | M3头=WAIT")
else:
    print("[窗口] 08:16:40→08:26:40 | 结算倒计时=07:20")
    print("[状态] live_shadow=RUNNING | RESEARCH ONLY | NO TRADE")
EOF
chmod +x "$FAKE_RENDERER"

M4_TEST_CALLS="$CALLS" bash "$ROOT_DIR/scripts/start_ten_minute_m4_future_oos.sh" \
  --binary "$FAKE_BINARY" \
  --source-dir "$TMP_DIR/source" \
  --model "$TMP_DIR/model/m4_dual_head_blended_model_v3.json" \
  --output-dir "$TMP_DIR/output" \
  --renderer "$FAKE_RENDERER" \
  --once >"$TMP_DIR/first-output"

grep -F "ten-minute-m4 oos init" "$CALLS"
grep -F "ten-minute-m4 oos update" "$CALLS"
if grep -Fq "ten-minute-m4 oos status" "$CALLS"; then exit 1; fi
grep -F "[窗口开始]" "$TMP_DIR/first-output"
grep -F "[M4预测]" "$TMP_DIR/first-output"
grep -F "[窗口]" "$TMP_DIR/first-output"
grep -F "[状态]" "$TMP_DIR/first-output"
if grep -Fq "M4 固定十分钟 Future OOS" "$TMP_DIR/first-output"; then exit 1; fi
if grep -Fq "Brier=" "$TMP_DIR/first-output"; then exit 1; fi
if grep -Fq "08:06:40" "$TMP_DIR/first-output"; then exit 1; fi
if grep -Fq "实际=UP" "$TMP_DIR/first-output"; then exit 1; fi
test -s "$TMP_DIR/output/m4_future_oos_dashboard_cursor_v1.txt"
grep -F "M4 固定十分钟 Future OOS" "$TMP_DIR/output/m4_future_oos_runtime.log"
grep -F "Brier=0.230873" "$TMP_DIR/output/m4_future_oos_runtime.log"

M4_TEST_CALLS="$CALLS" bash "$ROOT_DIR/scripts/start_ten_minute_m4_future_oos.sh" \
  --binary "$FAKE_BINARY" \
  --source-dir "$TMP_DIR/source" \
  --model "$TMP_DIR/model/m4_dual_head_blended_model_v3.json" \
  --output-dir "$TMP_DIR/output" \
  --renderer "$FAKE_RENDERER" \
  --once >"$TMP_DIR/second-output"

if grep -Fq "[窗口开始]" "$TMP_DIR/second-output"; then exit 1; fi
if grep -Fq "[M4预测]" "$TMP_DIR/second-output"; then exit 1; fi
grep -F "[窗口]" "$TMP_DIR/second-output"
grep -F "[状态]" "$TMP_DIR/second-output"
if grep -Fq "Brier=" "$TMP_DIR/second-output"; then exit 1; fi
